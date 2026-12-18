//! A checksum at the end of the firmware: CRC-32 of the whole flash image,
//! written as 4 bytes right after it.
//!
//! - Image: flash bytes from address 0 up to the last byte of the .hex, gaps
//!   filled with 0xFF (erased flash), padded with 0xFF to an even length (AVR word).
//! - CRC-32/ISO-HDLC (the zip one): poly 0x04C11DB7 reflected (0xEDB88320),
//!   init 0xFFFFFFFF, xorout 0xFFFFFFFF; check value of "123456789" = 0xCBF43926.
//! - Trailer: the CRC little-endian at the image's end address. A firmware can
//!   check itself by computing the CRC of flash `[0, end)` and comparing it with
//!   the 4 bytes at `end`.
//!
//! Works on any Intel HEX: the one avr-gcc builds and the one from Code Master.

use std::collections::BTreeMap;

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Bytes of an Intel HEX file by absolute address.
pub fn parse(text: &str) -> Result<BTreeMap<u32, u8>, String> {
    let mut mem = BTreeMap::new();
    let mut base = 0u32;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let err = |m: &str| format!("строка {}: {m}", n + 1);
        let body = line.strip_prefix(':').ok_or_else(|| err("нет «:»"))?;
        if body.len() % 2 != 0 || body.len() < 10 {
            return Err(err("неверная длина записи"));
        }
        let bytes: Vec<u8> = (0..body.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&body[i..i + 2], 16))
            .collect::<Result<_, _>>()
            .map_err(|_| err("не hex"))?;
        if bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return Err(err("неверная контрольная сумма записи"));
        }
        let len = bytes[0] as usize;
        if bytes.len() != len + 5 {
            return Err(err("длина данных не совпадает"));
        }
        let addr = u16::from_be_bytes([bytes[1], bytes[2]]) as u32;
        let data = &bytes[4..4 + len];
        match bytes[3] {
            0x00 => {
                for (i, b) in data.iter().enumerate() {
                    mem.insert(base + addr + i as u32, *b);
                }
            }
            0x01 => break,
            0x02 if len == 2 => base = (u16::from_be_bytes([data[0], data[1]]) as u32) << 4,
            0x04 if len == 2 => base = (u16::from_be_bytes([data[0], data[1]]) as u32) << 16,
            0x03 | 0x05 => {}
            t => return Err(err(&format!("неизвестный тип записи {t:02X}"))),
        }
    }
    if mem.is_empty() {
        return Err("в файле нет данных".into());
    }
    Ok(mem)
}

/// Flash image `[0, end)`, gaps = 0xFF.
pub fn image(mem: &BTreeMap<u32, u8>) -> Vec<u8> {
    let end = mem.keys().next_back().map(|a| a + 1).unwrap_or(0) as usize;
    let mut v = vec![0xFF; end];
    for (a, b) in mem {
        v[*a as usize] = *b;
    }
    v
}

/// What the .hex holds at its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Image size without the trailer, bytes.
    pub size: usize,
    /// CRC of the image without the last 4 bytes.
    pub crc: u32,
    /// The last 4 bytes equal the CRC of everything before them.
    pub has_trailer: bool,
}

pub fn check(text: &str) -> Result<Check, String> {
    let img = image(&parse(text)?);
    if img.len() >= 8 {
        let n = img.len() - 4;
        let stored = u32::from_le_bytes([img[n], img[n + 1], img[n + 2], img[n + 3]]);
        let crc = crc32(&img[..n]);
        if crc == stored {
            return Ok(Check { size: n, crc, has_trailer: true });
        }
    }
    let mut padded = img.clone();
    if padded.len() % 2 == 1 {
        padded.push(0xFF);
    }
    Ok(Check { size: padded.len(), crc: crc32(&padded), has_trailer: false })
}

fn record(addr: u16, kind: u8, data: &[u8]) -> String {
    let mut b = vec![data.len() as u8, (addr >> 8) as u8, addr as u8, kind];
    b.extend_from_slice(data);
    let sum = b.iter().fold(0u8, |a, x| a.wrapping_add(*x)).wrapping_neg();
    b.push(sum);
    let hex: String = b.iter().map(|x| format!("{x:02X}")).collect();
    format!(":{hex}")
}

/// The .hex with the CRC trailer appended (unchanged if it already has one).
/// Returns the new text and the check of the result.
pub fn append(text: &str) -> Result<(String, Check), String> {
    let c = check(text)?;
    if c.has_trailer {
        return Ok((text.to_string(), c));
    }
    let mem = parse(text)?;
    let odd = image(&mem).len() % 2 == 1;
    let end = c.size as u32; // already even
    let mut extra: Vec<String> = vec![];
    // pad byte for an odd image, then the CRC
    let mut tail: Vec<(u32, u8)> = vec![];
    if odd {
        tail.push((end - 1, 0xFF));
    }
    for (i, b) in c.crc.to_le_bytes().iter().enumerate() {
        tail.push((end + i as u32, *b));
    }
    let mut seg = u32::MAX;
    let mut i = 0;
    while i < tail.len() {
        let hi = tail[i].0 >> 16;
        if hi != seg {
            extra.push(record(0, 0x04, &(hi as u16).to_be_bytes()));
            seg = hi;
        }
        let start = tail[i].0;
        let mut data = vec![tail[i].1];
        while i + 1 < tail.len() && tail[i + 1].0 == tail[i].0 + 1 && tail[i + 1].0 >> 16 == hi {
            i += 1;
            data.push(tail[i].1);
        }
        extra.push(record(start as u16, 0x00, &data));
        i += 1;
    }
    // insert before the EOF record (or at the end if there is none)
    let mut out: Vec<String> = vec![];
    let mut done = false;
    for line in text.lines() {
        if !done && line.trim().to_uppercase().starts_with(":00000001") {
            out.append(&mut extra);
            done = true;
        }
        if !line.trim().is_empty() {
            out.push(line.trim().to_string());
        }
    }
    if !done {
        out.append(&mut extra);
        out.push(":00000001FF".into());
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let new = out.join(nl) + nl;
    let back = check(&new)?;
    if !back.has_trailer || back.crc != c.crc {
        return Err("проверка после записи CRC не сошлась".into());
    }
    Ok((new, back))
}

/// Append the CRC to a .hex file in place. Returns the check.
pub fn append_file(path: &std::path::Path) -> Result<Check, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (new, c) = append(&text)?;
    if new != text {
        std::fs::write(path, new).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = ":100000000C9427010C9454010C9454010C94540149\n:0300100001020DDD\n:00000001FF\n";

    #[test]
    fn crc_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn parses_and_appends() {
        let img = image(&parse(HEX).unwrap());
        assert_eq!(img.len(), 0x13);
        let c = check(HEX).unwrap();
        assert!(!c.has_trailer);
        assert_eq!(c.size, 0x14, "padded to even");
        let (new, c2) = append(HEX).unwrap();
        assert!(c2.has_trailer);
        assert_eq!(c2.size, 0x14);
        assert!(new.trim_end().ends_with(":00000001FF"));
        let img2 = image(&parse(&new).unwrap());
        assert_eq!(img2.len(), 0x18);
        assert_eq!(img2[0x13], 0xFF);
        assert_eq!(&img2[0x14..], &crc32(&img2[..0x14]).to_le_bytes());
        // idempotent
        assert_eq!(append(&new).unwrap().0, new);
    }

    #[test]
    fn crosses_64k_with_extended_address() {
        // one byte at 0xFFFD → image 0xFFFE long, CRC at 0xFFFE..0x10002
        let mut t = String::new();
        t.push_str(&record(0, 0x00, &[0x11]));
        t.push('\n');
        t.push_str(&record(0xFFFD, 0x00, &[0x22]));
        t.push_str("\n:00000001FF\n");
        let (new, c) = append(&t).unwrap();
        assert!(c.has_trailer);
        assert_eq!(c.size, 0xFFFE);
        assert!(new.contains(":020000040001F9"));
    }

    #[test]
    fn rejects_bad_records() {
        assert!(parse(":100000000C9427010C9454010C9454010C9454014A\n").is_err());
        assert!(parse("garbage").is_err());
    }
}
