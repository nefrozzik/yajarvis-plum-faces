use serde_json::Value;
use std::io::{self, Read, Write};
// YaJarvis process API 1. u32 little-endian length and one JSON object per call.
pub fn read(r: &mut impl Read) -> io::Result<Value> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if !(1..=4 << 20).contains(&len) {
        return Err(io::Error::other("invalid frame"));
    }
    let mut b = vec![0; len];
    r.read_exact(&mut b)?;
    serde_json::from_slice(&b).map_err(io::Error::other)
}
pub fn write(w: &mut impl Write, v: Value) -> io::Result<()> {
    let b = v.to_string();
    w.write_all(&(b.len() as u32).to_le_bytes())?;
    w.write_all(b.as_bytes())?;
    w.flush()
}
