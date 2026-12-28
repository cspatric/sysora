pub(crate) fn apply(base: &[u8], delta: &[u8], max_result: u64) -> Result<Vec<u8>, &'static str> {
    let mut cursor = 0_usize;
    let base_size = read_size(delta, &mut cursor).ok_or("truncated delta header")?;
    if base_size != base.len() as u64 {
        return Err("delta base size mismatch");
    }
    let result_size = read_size(delta, &mut cursor).ok_or("truncated delta header")?;
    if result_size > max_result {
        return Err("delta result too large");
    }
    let expected = usize::try_from(result_size).map_err(|_| "delta result too large")?;
    let mut result = Vec::with_capacity(expected.min(1 << 20));
    while cursor < delta.len() {
        let opcode = delta[cursor];
        cursor += 1;
        if opcode & 0x80 != 0 {
            let mut offset = 0_u64;
            let mut size = 0_u64;
            for bit in 0..4 {
                if opcode & (1 << bit) != 0 {
                    let byte = *delta.get(cursor).ok_or("truncated copy instruction")?;
                    cursor += 1;
                    offset |= u64::from(byte) << (8 * bit);
                }
            }
            for bit in 0..3 {
                if opcode & (0x10 << bit) != 0 {
                    let byte = *delta.get(cursor).ok_or("truncated copy instruction")?;
                    cursor += 1;
                    size |= u64::from(byte) << (8 * bit);
                }
            }
            if size == 0 {
                size = 0x10000;
            }
            let end = offset.checked_add(size).ok_or("copy range overflow")?;
            if end > base.len() as u64 {
                return Err("copy outside the base");
            }
            let start = usize::try_from(offset).map_err(|_| "copy range overflow")?;
            let stop = usize::try_from(end).map_err(|_| "copy range overflow")?;
            if result.len() as u64 + size > result_size {
                return Err("delta writes past its declared size");
            }
            result.extend_from_slice(&base[start..stop]);
        } else if opcode != 0 {
            let length = usize::from(opcode);
            let end = cursor.checked_add(length).ok_or("insert range overflow")?;
            let literal = delta.get(cursor..end).ok_or("truncated insert instruction")?;
            if result.len() as u64 + length as u64 > result_size {
                return Err("delta writes past its declared size");
            }
            result.extend_from_slice(literal);
            cursor = end;
        } else {
            return Err("reserved delta instruction");
        }
    }
    if result.len() != expected {
        return Err("delta result size mismatch");
    }
    Ok(result)
}

fn read_size(data: &[u8], cursor: &mut usize) -> Option<u64> {
    let mut size = 0_u64;
    let mut shift = 0_u32;
    loop {
        let byte = *data.get(*cursor)?;
        *cursor += 1;
        if shift > 56 {
            return None;
        }
        size |= u64::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            return Some(size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::apply;

    fn varint(mut value: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let low = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                bytes.push(low);
                return bytes;
            }
            bytes.push(low | 0x80);
        }
    }

    fn delta(base: usize, result: usize, instructions: &[u8]) -> Vec<u8> {
        let mut data = varint(base as u64);
        data.extend(varint(result as u64));
        data.extend_from_slice(instructions);
        data
    }

    #[test]
    fn copies_and_inserts_build_the_result() {
        let base = b"hello world";
        let instructions = [0x90, 5, 6, b' ', b'r', b'u', b's', b't', b'!', 0x91, 6, 5];
        let data = delta(base.len(), 5 + 6 + 5, &instructions);
        assert_eq!(apply(base, &data, 100).unwrap(), b"hello rust!world");
    }

    #[test]
    fn a_copy_size_of_zero_means_sixty_four_kibibytes() {
        let base = vec![7_u8; 0x10000];
        let data = delta(base.len(), 0x10000, &[0x80]);
        assert_eq!(apply(&base, &data, 0x20000).unwrap(), base);
    }

    #[test]
    fn every_malformed_delta_is_refused() {
        let base = b"0123456789";
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (delta(9, 1, &[1, b'a']), "delta base size mismatch"),
            (delta(10, 200, &[1, b'a']), "delta result too large"),
            (delta(10, 1, &[0]), "reserved delta instruction"),
            (delta(10, 1, &[3, b'a']), "truncated insert instruction"),
            (delta(10, 5, &[0x90, 11]), "copy outside the base"),
            (delta(10, 5, &[0x91, 8, 5]), "copy outside the base"),
            (delta(10, 1, &[0x90]), "truncated copy instruction"),
            (delta(10, 2, &[2, b'a', b'b', 1, b'c']), "delta writes past its declared size"),
            (delta(10, 3, &[1, b'a']), "delta result size mismatch"),
            (vec![0x80], "truncated delta header"),
            (vec![], "truncated delta header"),
        ];
        for (data, reason) in cases {
            assert_eq!(apply(base, &data, 100), Err(reason), "{data:?}");
        }
    }

    #[test]
    fn a_huge_declared_size_is_refused_before_anything_is_allocated() {
        let data = delta(10, 1 << 40, &[]);
        assert_eq!(apply(b"0123456789", &data, 1 << 20), Err("delta result too large"));
        let overlong = vec![0xff; 12];
        assert_eq!(apply(b"x", &overlong, 100), Err("truncated delta header"));
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let base = vec![42_u8; 64];
        for _ in 0..20_000 {
            let mut data = Vec::new();
            for _ in 0..(state % 40) {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                data.push(u8::try_from((state >> 8) & 0xff).unwrap());
            }
            let _ = apply(&base, &data, 1 << 16);
            let mut seeded = delta(64, (state % 100) as usize, &data);
            seeded.truncate((state % 60) as usize + 2);
            let _ = apply(&base, &seeded, 1 << 16);
        }
    }
}
