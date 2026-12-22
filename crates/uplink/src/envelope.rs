use sysora_protocol::{MAX_BOOT_ID_LEN, MAX_CONTENT_TYPE_LEN, MAX_ID_LEN, Record, RecordKind};

const VERSION: u8 = 1;
const FIXED: usize = 1 + 4 + 4 + 8 + 1 + 1 + 1;

pub(crate) fn encode(record: &Record) -> Option<Vec<u8>> {
    let boot = u8::try_from(record.boot_id.len()).ok()?;
    let id = u8::try_from(record.id.len()).ok()?;
    let content_type = u8::try_from(record.content_type.len()).ok()?;
    if record.boot_id.len() > MAX_BOOT_ID_LEN
        || record.id.len() > MAX_ID_LEN
        || record.content_type.len() > MAX_CONTENT_TYPE_LEN
    {
        return None;
    }
    let mut out = Vec::with_capacity(
        FIXED
            + record.boot_id.len()
            + record.id.len()
            + record.content_type.len()
            + record.payload.len(),
    );
    out.push(VERSION);
    out.extend_from_slice(&record.kind.code().to_le_bytes());
    out.extend_from_slice(&record.schema.to_le_bytes());
    out.extend_from_slice(&record.seq.to_le_bytes());
    out.push(boot);
    out.push(id);
    out.push(content_type);
    out.extend_from_slice(record.boot_id.as_bytes());
    out.extend_from_slice(record.id.as_bytes());
    out.extend_from_slice(record.content_type.as_bytes());
    out.extend_from_slice(&record.payload);
    Some(out)
}

struct Cursor<'a> {
    data: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.data.split_at_checked(count)?;
        self.data = tail;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|bytes| {
            let mut raw = [0_u8; 8];
            raw.copy_from_slice(bytes);
            u64::from_le_bytes(raw)
        })
    }

    fn text(&mut self, count: usize) -> Option<String> {
        String::from_utf8(self.take(count)?.to_vec()).ok()
    }
}

pub(crate) fn decode(bytes: &[u8], at_ms: u64) -> Option<Record> {
    let mut cursor = Cursor { data: bytes };
    if cursor.u8()? != VERSION {
        return None;
    }
    let kind = RecordKind::from_code(cursor.u32()?);
    let schema = cursor.u32()?;
    let seq = cursor.u64()?;
    let boot = usize::from(cursor.u8()?);
    let id = usize::from(cursor.u8()?);
    let content_type = usize::from(cursor.u8()?);
    let boot_id = cursor.text(boot)?;
    let id = cursor.text(id)?;
    let content_type = cursor.text(content_type)?;
    Some(Record {
        kind,
        schema,
        boot_id,
        seq,
        at_ms,
        content_type,
        payload: cursor.data.to_vec(),
        id,
    })
}

#[cfg(test)]
mod tests {
    use sysora_protocol::{Record, RecordKind};

    use super::{decode, encode};

    fn record() -> Record {
        Record {
            kind: RecordKind::Finding,
            schema: 2,
            boot_id: "18c-1f4-0".to_owned(),
            seq: 77,
            at_ms: 1_700_000_000_000,
            content_type: "application/json".to_owned(),
            payload: br#"{"rule":"memory.high_usage"}"#.to_vec(),
            id: "memory-1".to_owned(),
        }
    }

    #[test]
    fn a_record_round_trips_with_its_time_taken_from_the_spool() {
        let original = record();
        let bytes = encode(&original).unwrap();
        assert_eq!(decode(&bytes, original.at_ms).unwrap(), original);
    }

    #[test]
    fn empty_fields_and_unknown_kinds_round_trip() {
        let original = Record {
            kind: RecordKind::Unknown(900),
            schema: 0,
            boot_id: String::new(),
            seq: 0,
            at_ms: 5,
            content_type: String::new(),
            payload: Vec::new(),
            id: String::new(),
        };
        let bytes = encode(&original).unwrap();
        assert_eq!(decode(&bytes, 5).unwrap(), original);
    }

    #[test]
    fn oversized_text_fields_are_refused_when_encoding() {
        let mut too_long = record();
        too_long.boot_id = "x".repeat(129);
        assert!(encode(&too_long).is_none());
        let mut too_long = record();
        too_long.id = "x".repeat(129);
        assert!(encode(&too_long).is_none());
        let mut too_long = record();
        too_long.content_type = "x".repeat(65);
        assert!(encode(&too_long).is_none());
    }

    #[test]
    fn every_truncation_of_an_envelope_is_rejected_or_decodes_to_a_shorter_payload() {
        let bytes = encode(&record()).unwrap();
        let header_len = bytes.len() - record().payload.len();
        for cut in 0..header_len {
            assert!(decode(&bytes[..cut], 0).is_none(), "cut at {cut}");
        }
        for cut in header_len..=bytes.len() {
            let decoded = decode(&bytes[..cut], 0).unwrap();
            assert_eq!(decoded.payload.len(), cut - header_len);
        }
    }

    #[test]
    fn an_unknown_version_or_invalid_text_is_rejected() {
        let mut bytes = encode(&record()).unwrap();
        bytes[0] = 9;
        assert!(decode(&bytes, 0).is_none());
        let mut bytes = encode(&record()).unwrap();
        bytes[22] = 0xFF;
        assert!(decode(&bytes, 0).is_none());
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut state = 0x1234_5678_9ABC_DEF1_u64;
        for _ in 0..5000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let length = usize::try_from(state % 80).unwrap();
            let bytes: Vec<u8> = (0..length)
                .map(|index| u8::try_from((state >> (index % 7 * 8)) & 0xFF).unwrap())
                .collect();
            let _ = decode(&bytes, 0);
        }
    }
}
