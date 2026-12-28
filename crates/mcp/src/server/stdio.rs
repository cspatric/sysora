use std::io::{BufRead, BufReader, Read, Write};

use super::ServerCore;
use super::auth::Caller;

pub fn serve_stdio(
    core: &ServerCore,
    input: impl Read,
    mut output: impl Write,
) -> std::io::Result<()> {
    let caller = Caller::local();
    let mut reader = BufReader::new(input);
    let limit = core.max_message_bytes();
    loop {
        let mut line = Vec::new();
        let read = reader.by_ref().take(limit as u64 + 2).read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let oversized =
            line.len() > limit + 1 || (line.len() == limit + 1 && !line.ends_with(b"\n"));
        if oversized {
            let sink = [0_u8; 8192];
            while !line.ends_with(b"\n") {
                line.clear();
                let more = reader.by_ref().take(sink.len() as u64).read_until(b'\n', &mut line)?;
                if more == 0 {
                    break;
                }
            }
            let reply = crate::rpc::failure(
                &serde_json::Value::Null,
                crate::rpc::TOO_LARGE,
                "the message is over the limit",
            );
            output.write_all(reply.to_string().as_bytes())?;
            output.write_all(b"\n")?;
            output.flush()?;
            continue;
        }
        while line.last().is_some_and(|byte| *byte == b'\n' || *byte == b'\r') {
            line.pop();
        }
        if line.is_empty() {
            continue;
        }
        if let Some(reply) = core.handle_bytes(&caller, &line) {
            output.write_all(&reply)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}
