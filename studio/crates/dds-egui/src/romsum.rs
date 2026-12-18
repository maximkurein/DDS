//! Checksum at the end of the firmware, the same scheme as PriborTL7 / TL7 Studio
//! (`ROM.c → ROMTest()`, `Hex2BinAndSelectCheckSum.py`, TL7 Studio `core/hex.rs`):
//!
//! - the image is the whole flash of the 1887ВЕ7Т, 128 KB from address 0, 0xFF where
//!   the HEX has nothing (erased flash);
//! - the checksum is the sum of big-endian 16-bit words from 0 to `size − 2`,
//!   modulo 0x10000;
//! - it is stored big-endian in the last word of flash (0x1FFFE–0x1FFFF).
//!
//! Files next to the .hex, as the TL7 tool makes them:
//! - `name.bin`        — the image as is;
//! - `name_csReal.bin` — the image with the real sum in the last word (what is usually flashed);
//! - `name_cs.bin`     — only in the rare case a fixed sum is wanted: a correction word
//!   right after the program makes the sum equal to the target, stored at the end.
//!
//! The studio also appends the real sum to `dds_fw.hex` itself (a record at
//! 0x1FFFE), so avrdude and Code Master get it from the .hex as well.

use std::path::{Path, PathBuf};

/// 1887ВЕ7Т: 128 KB flash from address 0.
pub const SIZE: usize = 0x2_0000;
pub const SUM_START: usize = 0;
pub const SUM_ADDR: usize = SIZE - 2;

#[derive(Clone, Debug)]
pub struct Image {
    pub data: Vec<u8>,
    /// Last + 1 address of the program (the checksum word not counted).
    pub end: usize,
    /// The HEX itself has bytes in the checksum word.
    pub has_word: bool,
}

pub fn sum_words(b: &[u8]) -> u16 {
    b.chunks(2).fold(0u16, |s, w| s.wrapping_add(u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)])))
}

pub fn parse(text: &str) -> Result<Image, String> {
    let mut data = vec![0xFFu8; SIZE];
    let (mut end, mut bytes, mut outside, mut any) = (0usize, 0usize, 0usize, false);
    let mut has_word = false;
    let mut upper: u32 = 0;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let err = |s: &str| format!("строка {}: {}", n + 1, s);
        let body = line.strip_prefix(':').ok_or_else(|| err("нет «:» в начале"))?;
        if !body.is_ascii() || body.len() % 2 != 0 {
            return Err(err("запись не из пар шестнадцатеричных цифр"));
        }
        let raw: Vec<u8> = (0..body.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&body[i..i + 2], 16))
            .collect::<Result<_, _>>()
            .map_err(|_| err("не шестнадцатеричная цифра"))?;
        if raw.len() < 5 || raw.len() != raw[0] as usize + 5 {
            return Err(err("длина записи не совпадает"));
        }
        if raw.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return Err(err("контрольная сумма записи"));
        }
        let addr = u16::from_be_bytes([raw[1], raw[2]]) as u32;
        let payload = &raw[4..raw.len() - 1];
        match raw[3] {
            0x00 => {
                for (i, b) in payload.iter().enumerate() {
                    let a = upper.wrapping_add(addr).wrapping_add(i as u32) as usize;
                    if a < SIZE {
                        data[a] = *b;
                        if a >= SUM_ADDR {
                            has_word = true;
                        } else {
                            any = true;
                            end = end.max(a + 1);
                        }
                        bytes += 1;
                    } else {
                        outside += 1;
                    }
                }
            }
            0x01 => break,
            0x02 if payload.len() == 2 => upper = (u16::from_be_bytes([payload[0], payload[1]]) as u32) << 4,
            0x04 if payload.len() == 2 => upper = (u16::from_be_bytes([payload[0], payload[1]]) as u32) << 16,
            0x03 | 0x05 => {}
            t => return Err(err(&format!("тип записи {t:02X}"))),
        }
    }
    if outside > 0 {
        return Err(format!("{outside} байт HEX лежат за пределами 128 КБ flash"));
    }
    if bytes == 0 || !any {
        return Err("в файле нет данных".into());
    }
    Ok(Image { data, end, has_word })
}

impl Image {
    /// Sum of words `0 .. size − 2`.
    pub fn sum(&self) -> u16 {
        sum_words(&self.data[SUM_START..SUM_ADDR])
    }
    /// Word stored in the last two bytes.
    pub fn stored(&self) -> u16 {
        u16::from_be_bytes([self.data[SUM_ADDR], self.data[SUM_ADDR + 1]])
    }
    /// The stored word is the real sum.
    pub fn ok(&self) -> bool {
        self.has_word && self.stored() == self.sum()
    }
    /// Where the correction word goes: right after the program, even address.
    pub fn program_end(&self) -> usize {
        (self.end + 1) & !1
    }
    /// `_csReal.bin`: the real sum stored at the end.
    pub fn with_real(&self) -> Image {
        let mut im = self.clone();
        let s = self.sum();
        im.data[SUM_ADDR] = (s >> 8) as u8;
        im.data[SUM_ADDR + 1] = s as u8;
        im.has_word = true;
        im
    }
    /// `_cs.bin`: correction word after the program so that the sum is `target`,
    /// `target` stored at the end. Returns the image and the word written.
    pub fn with_target(&self, target: u16) -> Result<(Image, u16), String> {
        let pe = self.program_end();
        if pe + 2 > SUM_ADDR {
            return Err("программа доходит до ячейки суммы — некуда положить слово подбора".into());
        }
        let mut im = self.clone();
        let old = u16::from_be_bytes([im.data[pe], im.data[pe + 1]]);
        let fix = target.wrapping_sub(self.sum().wrapping_sub(old));
        im.data[pe] = (fix >> 8) as u8;
        im.data[pe + 1] = fix as u8;
        im.data[SUM_ADDR] = (target >> 8) as u8;
        im.data[SUM_ADDR + 1] = target as u8;
        im.has_word = true;
        Ok((im, fix))
    }
}

fn record(addr: u16, kind: u8, data: &[u8]) -> String {
    let mut b = vec![data.len() as u8, (addr >> 8) as u8, addr as u8, kind];
    b.extend_from_slice(data);
    b.push(b.iter().fold(0u8, |a, x| a.wrapping_add(*x)).wrapping_neg());
    format!(":{}", b.iter().map(|x| format!("{x:02X}")).collect::<String>())
}

/// The .hex with the real sum in the last word of flash (unchanged if it is there).
pub fn hex_with_real(text: &str) -> Result<(String, Image), String> {
    let img = parse(text)?;
    if img.ok() {
        return Ok((text.to_string(), img));
    }
    if img.has_word {
        return Err(format!(
            "в .hex уже записано слово КС {:04X}, а сумма {:04X} — пересоберите файл",
            img.stored(),
            img.sum()
        ));
    }
    let s = img.sum();
    let hi = (SUM_ADDR >> 16) as u16;
    let mut extra = vec![
        record(0, 0x04, &hi.to_be_bytes()),
        record(SUM_ADDR as u16, 0x00, &s.to_be_bytes()),
        record(0, 0x04, &[0, 0]),
    ];
    let mut out: Vec<String> = vec![];
    let mut done = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !done && line.to_uppercase().starts_with(":00000001") {
            out.append(&mut extra);
            done = true;
        }
        out.push(line.to_string());
    }
    if !done {
        out.append(&mut extra);
        out.push(":00000001FF".into());
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let new = out.join(nl) + nl;
    let back = parse(&new)?;
    if !back.ok() {
        return Err("проверка после записи КС не сошлась".into());
    }
    Ok((new, back))
}

/// What was written for a .hex.
#[derive(Clone, Debug)]
pub struct Written {
    pub sum: u16,
    pub end: usize,
    pub files: Vec<PathBuf>,
    /// `_cs.bin`: (target, correction word).
    pub target: Option<(u16, u16)>,
}

/// `name.bin`, `name_csReal.bin` and, with a target, `name_cs.bin` next to `hex`.
/// With `in_place`, the real sum is also appended to the .hex itself.
pub fn convert(hex: &Path, target: Option<u16>, in_place: bool) -> Result<Written, String> {
    let text = std::fs::read_to_string(hex).map_err(|e| format!("{}: {e}", hex.display()))?;
    let img = if in_place {
        let (new, img) = hex_with_real(&text)?;
        if new != text {
            std::fs::write(hex, new).map_err(|e| format!("{}: {e}", hex.display()))?;
        }
        img
    } else {
        parse(&text)?
    };
    // the plain image never carries the word (as the TL7 tool's name.bin)
    let mut plain = img.clone();
    plain.data[SUM_ADDR] = 0xFF;
    plain.data[SUM_ADDR + 1] = 0xFF;
    plain.has_word = false;
    let stem = hex.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let at = |suffix: &str| hex.with_file_name(format!("{stem}{suffix}.bin"));
    let write = |p: &PathBuf, d: &[u8]| std::fs::write(p, d).map_err(|e| format!("{}: {e}", p.display()));
    let (bin, real) = (at(""), at("_csReal"));
    write(&bin, &plain.data)?;
    write(&real, &plain.with_real().data)?;
    let mut files = vec![real, bin];
    let mut tgt = None;
    if let Some(t) = target {
        let (cs, fix) = plain.with_target(t)?;
        let p = at("_cs");
        write(&p, &cs.data)?;
        files.push(p);
        tgt = Some((t, fix));
    }
    Ok(Written { sum: plain.sum(), end: plain.end, files, target: tgt })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = ":100000000C9427010C9454010C9454010C94540149\n:0300100001020DDD\n:00000001FF\n";

    #[test]
    fn sum_is_tl7_style() {
        // big-endian words, gaps 0xFF
        assert_eq!(sum_words(&[0x12, 0x34, 0x00, 0x01]), 0x1235);
        let img = parse(HEX).unwrap();
        assert_eq!((img.end, img.has_word), (0x13, false));
        let mut expect = vec![0xFFu8; SUM_ADDR];
        expect[..0x13].copy_from_slice(&img.data[..0x13]);
        assert_eq!(img.sum(), sum_words(&expect));
    }

    #[test]
    fn hex_gets_the_word_at_the_end_of_flash() {
        let (new, img) = hex_with_real(HEX).unwrap();
        assert!(img.ok());
        assert!(new.contains(":020000040001F9"), "{new}");
        assert!(new.trim_end().ends_with(":00000001FF"));
        assert_eq!(hex_with_real(&new).unwrap().0, new, "idempotent");
        let back = parse(&new).unwrap();
        assert_eq!(back.stored(), back.sum());
        assert_eq!(back.end, 0x13, "the word is not part of the program");
    }

    #[test]
    fn target_and_real_images() {
        let img = parse(HEX).unwrap();
        let real = img.with_real();
        assert_eq!(real.stored(), img.sum());
        let (cs, fix) = img.with_target(0xC494).unwrap();
        assert_eq!((cs.sum(), cs.stored()), (0xC494, 0xC494));
        assert_eq!(u16::from_be_bytes([cs.data[0x14], cs.data[0x15]]), fix, "right after the program, even address");
    }

    #[test]
    fn convert_writes_bins() {
        let dir = std::env::temp_dir().join(format!("dds-romsum-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hex = dir.join("fw.hex");
        std::fs::write(&hex, HEX).unwrap();
        let w = convert(&hex, Some(0x1234), true).unwrap();
        let real = std::fs::read(dir.join("fw_csReal.bin")).unwrap();
        assert_eq!(real.len(), SIZE);
        assert_eq!(u16::from_be_bytes([real[SUM_ADDR], real[SUM_ADDR + 1]]), w.sum);
        assert_eq!(sum_words(&real[..SUM_ADDR]), w.sum);
        let plain = std::fs::read(dir.join("fw.bin")).unwrap();
        assert_eq!(&plain[SUM_ADDR..], &[0xFF, 0xFF]);
        let cs = std::fs::read(dir.join("fw_cs.bin")).unwrap();
        assert_eq!(sum_words(&cs[..SUM_ADDR]), 0x1234);
        assert!(parse(&std::fs::read_to_string(&hex).unwrap()).unwrap().ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(":100000000C9427010C9454010C9454010C9454014A\n").is_err());
        assert!(parse("garbage").is_err());
        // data beyond 128 KB
        let t = format!("{}\n{}\n:00000001FF\n", record(0, 0x04, &[0, 2]), record(0, 0, &[1]));
        assert!(parse(&t).is_err());
    }
}
