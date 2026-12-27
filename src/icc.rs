//! Selective ICC reader. It pulls the description, the profile ID and the
//! video-card gamma tag out of the tag table and does not interpret the rest.

use std::fs;
use std::path::Path;

/// Stored XYZ LUT + matrix profile used by the reader tests.
#[cfg(test)]
pub const DEFAULT_PROFILE: &str = r"";

/// What the tray window shows about one profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    pub path: String,
    pub byte_len: u64,
    pub profile_id: [u8; 16],
    pub description: String,
    pub vcgt: Vcgt,
}

/// Calibration curves stored in the `vcgt` tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vcgt {
    /// One table per channel. Samples are the raw stored integers.
    Table {
        channels: u16,
        entry_count: u16,
        entry_size: u16,
        samples: Vec<Vec<u16>>,
    },
    /// Parametric gamma. The stage-1 window only reports the channel count.
    Formula {
        channels: u16,
    },
    Missing,
}

impl Vcgt {
    pub fn summary_in(&self, lang: crate::locale::Lang) -> String {
        match self {
            Self::Table {
                channels,
                entry_count,
                entry_size,
                ..
            } => format!(
                "{}, {}, {}, {} {}",
                crate::locale::text(lang, "table"),
                channel_count(lang, *channels),
                point_count(lang, *entry_count),
                if *entry_size == 1 { 8 } else { 16 },
                crate::locale::text(lang, "bits per point")
            ),
            Self::Formula { channels } => {
                format!(
                    "{}, {}",
                    crate::locale::text(lang, "formula"),
                    channel_count(lang, *channels)
                )
            }
            Self::Missing => crate::locale::text(lang, "not in the profile").to_string(),
        }
    }
}

fn channel_count(lang: crate::locale::Lang, count: u16) -> String {
    if lang == crate::locale::Lang::Cs {
        count_cs(count, "kanál", "kanály", "kanálů")
    } else if count == 1 {
        "1 channel".to_string()
    } else {
        format!("{count} channels")
    }
}

fn point_count(lang: crate::locale::Lang, count: u16) -> String {
    if lang == crate::locale::Lang::Cs {
        count_cs(count, "bod", "body", "bodů")
    } else if count == 1 {
        "1 point".to_string()
    } else {
        format!("{count} points")
    }
}

/// Sixteen header bytes, shown as eight groups of four hex digits.
pub fn format_profile_id(id: &[u8; 16]) -> String {
    id.chunks(2)
        .map(|pair| format!("{:02x}{:02x}", pair[0], pair[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn load_profile(path: &Path) -> Result<ProfileInfo, String> {
    let data = fs::read(path).map_err(|error| format!("cannot read the file: {error}"))?;
    let mut info = parse_profile(&data)?;
    info.path = path.display().to_string();
    info.byte_len = data.len() as u64;
    Ok(info)
}

pub fn parse_profile(data: &[u8]) -> Result<ProfileInfo, String> {
    if data.len() < 132 {
        return Err("the file is shorter than an ICC header".to_string());
    }
    if &data[36..40] != b"acsp" {
        return Err("missing acsp signature, the file is not an ICC profile".to_string());
    }

    let declared = u32_at(data, 0) as usize;
    if declared > data.len() {
        return Err(format!(
            "header says {declared} B, the file has only {} B",
            data.len()
        ));
    }

    let mut profile_id = [0u8; 16];
    profile_id.copy_from_slice(&data[84..100]);

    let tag_count = u32_at(data, 128) as usize;
    let table_end = 132 + tag_count * 12;
    if tag_count > 1_000_000 || table_end > data.len() {
        return Err("the tag table is truncated".to_string());
    }

    let mut description = None;
    let mut vcgt = Vcgt::Missing;
    for index in 0..tag_count {
        let entry = 132 + index * 12;
        let signature = &data[entry..entry + 4];
        let offset = u32_at(data, entry + 4) as usize;
        let size = u32_at(data, entry + 8) as usize;
        if signature != b"desc" && signature != b"vcgt" {
            continue;
        }
        let end = offset.checked_add(size).ok_or("tag offset overflowed")?;
        if offset < 128 || end > data.len() || size < 8 {
            return Err(format!(
                "tag {} points outside the file",
                tag_name(signature)
            ));
        }
        let tag = &data[offset..end];
        if signature == b"desc" {
            description = Some(parse_desc(tag)?);
        } else {
            vcgt = parse_vcgt(tag)?;
        }
    }

    Ok(ProfileInfo {
        path: String::new(),
        byte_len: data.len() as u64,
        profile_id,
        description: description.unwrap_or_else(|| "(profile has no description)".to_string()),
        vcgt,
    })
}

fn parse_desc(tag: &[u8]) -> Result<String, String> {
    if &tag[..4] != b"desc" {
        return Err(format!(
            "description type is {}, expected desc",
            tag_name(&tag[..4])
        ));
    }
    if tag.len() < 12 {
        return Err("description tag is truncated".to_string());
    }
    let count = u32_at(tag, 8) as usize;
    if count == 0 {
        return Ok(String::new());
    }
    let end = 12 + count;
    if end > tag.len() {
        return Err("description text runs past the end of the tag".to_string());
    }
    let bytes = &tag[12..end];
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn parse_vcgt(tag: &[u8]) -> Result<Vcgt, String> {
    if &tag[..4] != b"vcgt" {
        return Err(format!(
            "vcgt type is {}, expected vcgt",
            tag_name(&tag[..4])
        ));
    }
    if tag.len() < 12 {
        return Err("vcgt tag is truncated".to_string());
    }
    match u32_at(tag, 8) {
        0 => parse_vcgt_table(tag),
        1 => {
            if tag.len() < 14 {
                return Err("vcgt formula is truncated".to_string());
            }
            Ok(Vcgt::Formula {
                channels: u16_at(tag, 12),
            })
        }
        other => Err(format!("unknown vcgt kind {other}")),
    }
}

fn parse_vcgt_table(tag: &[u8]) -> Result<Vcgt, String> {
    if tag.len() < 18 {
        return Err("vcgt table is truncated".to_string());
    }
    let channels = u16_at(tag, 12);
    let entry_count = u16_at(tag, 14);
    let entry_size = u16_at(tag, 16);
    if channels == 0 || entry_count == 0 || (entry_size != 1 && entry_size != 2) {
        return Err(format!(
            "vcgt table has channels {channels}, points {entry_count}, size {entry_size}"
        ));
    }
    let sample_bytes = channels as usize * entry_count as usize * entry_size as usize;
    let data_end = 18 + sample_bytes;
    if data_end > tag.len() {
        return Err("vcgt samples run past the end of the tag".to_string());
    }
    let raw = &tag[18..data_end];
    let mut samples = Vec::with_capacity(channels as usize);
    for channel in 0..channels as usize {
        let mut row = Vec::with_capacity(entry_count as usize);
        for entry in 0..entry_count as usize {
            let at = (channel * entry_count as usize + entry) * entry_size as usize;
            let value = if entry_size == 1 {
                raw[at] as u16
            } else {
                u16::from_be_bytes([raw[at], raw[at + 1]])
            };
            row.push(value);
        }
        samples.push(row);
    }
    Ok(Vcgt::Table {
        channels,
        entry_count,
        entry_size,
        samples,
    })
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(data[offset..offset + 4].try_into().expect("four bytes"))
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes(data[offset..offset + 2].try_into().expect("two bytes"))
}

pub(crate) fn count_cs(count: u16, one: &str, few: &str, many: &str) -> String {
    let word = match count {
        1 => one,
        2..=4 => few,
        _ => many,
    };
    format!("{count} {word}")
}

fn tag_name(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_description_id_and_table_and_skips_other_tags() {
        let profile = fixture();
        let info = parse_profile(&profile).expect("fixture");
        assert_eq!(info.description, "Huerig test");
        assert_eq!(
            format_profile_id(&info.profile_id),
            "0001 0203 0405 0607 0809 0a0b 0c0d 0e0f"
        );
        match info.vcgt {
            Vcgt::Table {
                channels,
                entry_count,
                entry_size,
                samples,
            } => {
                assert_eq!((channels, entry_count, entry_size), (1, 2, 2));
                assert_eq!(samples, vec![vec![0, 65535]]);
            }
            other => panic!("expected table, got {other:?}"),
        }
    }

    #[test]
    fn rejects_a_file_that_is_not_an_icc() {
        let error = parse_profile(b"not a profile").expect_err("short junk");
        assert!(error.contains("header") || error.contains("shorter"));
    }

    #[test]
    fn reads_the_displaycal_xyzlut_profile_when_present() {
        let path = Path::new(DEFAULT_PROFILE);
        if !path.is_file() {
            return;
        }
        let info = load_profile(path).expect("stored profile");
        assert!(
            info.description.contains("XYZLUT+MTX"),
            "{}",
            info.description
        );
        assert_eq!(info.byte_len, 654_548);
        match info.vcgt {
            Vcgt::Table {
                channels,
                entry_count,
                entry_size,
                samples,
            } => {
                assert_eq!((channels, entry_count, entry_size), (3, 256, 2));
                assert_eq!(samples[0][0], 0);
                assert!(samples[0][255] > 60_000);
            }
            other => panic!("expected a vcgt table, got {other:?}"),
        }
    }

    fn fixture() -> Vec<u8> {
        let desc_text = b"Huerig test\0";
        let mut desc = vec![0u8; 12];
        desc[..4].copy_from_slice(b"desc");
        desc[8..12].copy_from_slice(&(desc_text.len() as u32).to_be_bytes());
        desc.extend_from_slice(desc_text);
        while desc.len() % 4 != 0 {
            desc.push(0);
        }

        let mut vcgt = vec![0u8; 18];
        vcgt[..4].copy_from_slice(b"vcgt");
        vcgt[12..14].copy_from_slice(&1u16.to_be_bytes());
        vcgt[14..16].copy_from_slice(&2u16.to_be_bytes());
        vcgt[16..18].copy_from_slice(&2u16.to_be_bytes());
        vcgt.extend_from_slice(&0u16.to_be_bytes());
        vcgt.extend_from_slice(&65535u16.to_be_bytes());
        while vcgt.len() % 4 != 0 {
            vcgt.push(0);
        }

        let tag_count = 3u32;
        let table_bytes = 4 + tag_count as usize * 12;
        let desc_offset = 128 + table_bytes;
        let vcgt_offset = desc_offset + desc.len();
        let junk_offset = vcgt_offset + vcgt.len();
        let junk = b"mft2junk";
        let size = junk_offset + junk.len();

        let mut data = vec![0u8; size];
        data[..4].copy_from_slice(&(size as u32).to_be_bytes());
        data[36..40].copy_from_slice(b"acsp");
        for (index, byte) in (0u8..16).enumerate() {
            data[84 + index] = byte;
        }
        data[128..132].copy_from_slice(&tag_count.to_be_bytes());
        write_entry(&mut data, 132, b"desc", desc_offset, desc.len());
        write_entry(&mut data, 144, b"vcgt", vcgt_offset, vcgt.len());
        write_entry(&mut data, 156, b"A2B0", junk_offset, junk.len());
        data[desc_offset..desc_offset + desc.len()].copy_from_slice(&desc);
        data[vcgt_offset..vcgt_offset + vcgt.len()].copy_from_slice(&vcgt);
        data[junk_offset..junk_offset + junk.len()].copy_from_slice(junk);
        data
    }

    fn write_entry(data: &mut [u8], at: usize, signature: &[u8; 4], offset: usize, size: usize) {
        data[at..at + 4].copy_from_slice(signature);
        data[at + 4..at + 8].copy_from_slice(&(offset as u32).to_be_bytes());
        data[at + 8..at + 12].copy_from_slice(&(size as u32).to_be_bytes());
    }
}
