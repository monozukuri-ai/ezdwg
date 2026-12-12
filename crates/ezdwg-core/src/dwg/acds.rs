//! The data store section `AcDb:AcDsPrototype_1b` (R2013 and later).
//!
//! AutoCAD 2013 and later keep the ACIS data of 3DSOLID, REGION, BODY and the
//! surface entities out of the object records. The section holds it as binary
//! data records, each under the handle of its entity.
//!
//! Layout (little endian):
//!
//! - File header: the signature `jard`; at 24 the offset of the segment index,
//!   at 32 its number of entries, at 40 the number of the data index segment.
//! - Every segment starts with the signature 0xD5AC and a six character name,
//!   in a 48 byte header.
//! - `segidx`: after the header, a `u64` offset and a `u32` size per segment.
//!   The position of an entry is the number of the segment.
//! - `datidx`: after the header, a `u32` record count and a `u32`, then per
//!   record a `u32` segment number, the `u32` offset of its record header and
//!   a `u32` schema number.
//! - `_data_`: after the header, 20 byte record headers (`u32` 20, `u32`,
//!   `u64` handle, `u32` data offset), then the record data. The data area
//!   starts at 16 times the value at 36 of the segment header. A record is a
//!   `u32` length and that many bytes.
//! - Large data: the length field holds 0xBB106BB1 and the record is a
//!   reference instead: `u64` total size, `u32` page count, `u32` record size,
//!   `u32` page size, `u32` last page size, two `u32`, then a `u32` segment
//!   number and a `u32` size per page. A page is a `blob01` segment whose data
//!   starts 32 bytes after the segment header.

use std::collections::HashMap;

use crate::entities::modeler_geometry::is_sab;

/// Name of the data store section in the section directory.
pub const DATA_STORE_SECTION: &str = "AcDb:AcDsPrototype_1b";

const SEGMENT_HEADER_LEN: usize = 48;
const RECORD_HEADER_LEN: usize = 20;
const BLOB_PAGE_HEADER_LEN: usize = 32;
const BLOB_REFERENCE: u32 = 0xBB10_6BB1;

/// ACIS data (SAB streams) of the data store section, by entity handle.
///
/// Records that are not SAB streams (entity thumbnails) are left out, as are
/// records that cannot be read. An unreadable section yields an empty map.
pub fn acis_data_by_handle(section: &[u8]) -> HashMap<u64, Vec<u8>> {
    let mut found = HashMap::new();
    let Some(store) = DataStore::parse(section) else {
        return found;
    };
    for (segment, header_at) in store.record_headers() {
        let Some((handle, data)) = store.sab_record(segment, header_at) else {
            continue;
        };
        found.insert(handle, data);
    }
    found
}

#[derive(Clone, Copy)]
struct Segment {
    offset: usize,
    size: usize,
}

struct DataStore<'a> {
    data: &'a [u8],
    segments: Vec<Segment>,
    data_index: Option<usize>,
}

impl<'a> DataStore<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if !data.starts_with(b"jard") {
            return None;
        }
        let index_at = usize_at(data, 24)?;
        let count = usize_at(data, 32)?;
        if !is_segment(data, index_at, b"segidx") {
            return None;
        }
        let entries_at = index_at.checked_add(SEGMENT_HEADER_LEN)?;
        // Twelve bytes per entry: the table cannot be longer than the section.
        if count > data.len().saturating_sub(entries_at) / 12 {
            return None;
        }
        let segments = (0..count)
            .map(|number| {
                let at = entries_at + number * 12;
                let offset = u64_at(data, at).and_then(|value| usize::try_from(value).ok());
                let size = usize_at(data, at + 8);
                match (offset, size) {
                    (Some(offset), Some(size)) => Segment { offset, size },
                    _ => Segment { offset: 0, size: 0 },
                }
            })
            .collect();
        Some(Self {
            data,
            segments,
            data_index: usize_at(data, 40),
        })
    }

    /// Start of the segment `number` when it has the given name.
    fn segment(&self, number: usize, name: &[u8; 6]) -> Option<Segment> {
        let segment = *self.segments.get(number)?;
        (segment.offset != 0 && is_segment(self.data, segment.offset, name)).then_some(segment)
    }

    /// Where a segment ends: its stated size, bounded by the section.
    fn segment_end(&self, segment: Segment) -> usize {
        segment
            .offset
            .saturating_add(segment.size)
            .min(self.data.len())
    }

    /// `(data segment, position of the record header)` of every record: the
    /// records the data index lists or, without a readable data index, every
    /// record header of every data segment.
    fn record_headers(&self) -> Vec<(Segment, usize)> {
        let listed = self.listed_record_headers();
        if !listed.is_empty() {
            return listed;
        }
        let mut found = Vec::new();
        for number in 0..self.segments.len() {
            let Some(segment) = self.segment(number, b"_data_") else {
                continue;
            };
            let Some(data_start) = self.record_data_start(segment) else {
                continue;
            };
            let mut at = segment.offset + SEGMENT_HEADER_LEN;
            while at + RECORD_HEADER_LEN <= data_start
                && u32_at(self.data, at) == Some(RECORD_HEADER_LEN as u32)
            {
                found.push((segment, at));
                at += RECORD_HEADER_LEN;
            }
        }
        found
    }

    fn listed_record_headers(&self) -> Vec<(Segment, usize)> {
        let mut found = Vec::new();
        let Some(index) = self
            .data_index
            .and_then(|number| self.segment(number, b"datidx"))
        else {
            return found;
        };
        let entries_at = index.offset + SEGMENT_HEADER_LEN + 8;
        let Some(count) = usize_at(self.data, index.offset + SEGMENT_HEADER_LEN) else {
            return found;
        };
        let end = self.segment_end(index);
        if count > end.saturating_sub(entries_at) / 12 {
            return found;
        }
        for entry in 0..count {
            let at = entries_at + entry * 12;
            let (Some(number), Some(header_offset)) =
                (usize_at(self.data, at), usize_at(self.data, at + 4))
            else {
                continue;
            };
            let Some(segment) = self.segment(number, b"_data_") else {
                continue;
            };
            let Some(header_at) = (segment.offset + SEGMENT_HEADER_LEN).checked_add(header_offset)
            else {
                continue;
            };
            found.push((segment, header_at));
        }
        found
    }

    /// Start of the record data of a data segment.
    fn record_data_start(&self, segment: Segment) -> Option<usize> {
        let units = usize_at(self.data, segment.offset.checked_add(36)?)?;
        let start = segment.offset.checked_add(units.checked_mul(16)?)?;
        (start >= segment.offset + SEGMENT_HEADER_LEN && start <= self.segment_end(segment))
            .then_some(start)
    }

    /// The record behind a record header, when it is a SAB stream.
    fn sab_record(&self, segment: Segment, header_at: usize) -> Option<(u64, Vec<u8>)> {
        let data_start = self.record_data_start(segment)?;
        if header_at.checked_add(RECORD_HEADER_LEN)? > data_start
            || u32_at(self.data, header_at)? != RECORD_HEADER_LEN as u32
        {
            return None;
        }
        let handle = u64_at(self.data, header_at + 8)?;
        let at = data_start.checked_add(usize_at(self.data, header_at + 16)?)?;
        let end = self.segment_end(segment);
        let length = u32_at(self.data, at)?;
        if length == BLOB_REFERENCE {
            return self.paged_sab(at, end).map(|data| (handle, data));
        }
        let start = at.checked_add(4)?;
        let stop = start.checked_add(length as usize)?;
        if stop > end {
            return None;
        }
        let data = &self.data[start..stop];
        is_sab(data).then(|| (handle, data.to_vec()))
    }

    /// Data of a blob reference at `at`, joined from its pages.
    fn paged_sab(&self, at: usize, end: usize) -> Option<Vec<u8>> {
        let total = usize::try_from(u64_at(self.data, at + 4)?).ok()?;
        let pages = usize_at(self.data, at + 12)?;
        let entries_at = at.checked_add(36)?;
        if pages == 0 || total > self.data.len() || pages > end.saturating_sub(entries_at) / 8 {
            return None;
        }
        let mut data = Vec::new();
        for page in 0..pages {
            let entry = entries_at + page * 8;
            let number = usize_at(self.data, entry)?;
            let size = usize_at(self.data, entry + 4)?;
            let segment = self.segment(number, b"blob01")?;
            let start = segment.offset + SEGMENT_HEADER_LEN + BLOB_PAGE_HEADER_LEN;
            let stop = start.checked_add(size)?;
            if stop > self.segment_end(segment) {
                return None;
            }
            let bytes = &self.data[start..stop];
            if page == 0 {
                if !is_sab(bytes) {
                    return None;
                }
                data.reserve_exact(total);
            }
            data.extend_from_slice(bytes);
        }
        (data.len() == total).then_some(data)
    }
}

fn is_segment(data: &[u8], offset: usize, name: &[u8; 6]) -> bool {
    data.get(offset..)
        .and_then(|rest| rest.get(..8))
        .is_some_and(|head| head[..2] == [0xAC, 0xD5] && head[2..] == name[..])
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    Some(u32::from_le_bytes(*bytes))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    let bytes = data.get(at..)?.first_chunk::<8>()?;
    Some(u64::from_le_bytes(*bytes))
}

fn usize_at(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32_at(data, at)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAB_END: &[u8] = b"\x0e\x03End\x0e\x02of\x0e\x03ASM\x0d\x04data";

    fn sab(fill: usize) -> Vec<u8> {
        let mut data = b"ACIS BinaryFile".to_vec();
        data.extend(std::iter::repeat_n(0x5A, fill));
        data.extend_from_slice(SAB_END);
        data
    }

    fn segment(name: &[u8; 6], number: u32, body: &[u8], data_units: u32) -> Vec<u8> {
        let mut out = vec![0xAC, 0xD5];
        out.extend_from_slice(name);
        out.extend_from_slice(&number.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let size = (SEGMENT_HEADER_LEN + body.len()).next_multiple_of(64) as u32;
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(&data_units.to_le_bytes());
        out.extend_from_slice(&[0x55; 8]);
        out.extend_from_slice(body);
        out.resize(size as usize, 0x70);
        out
    }

    fn record_header(handle: u64, offset: u32) -> Vec<u8> {
        let mut out = (RECORD_HEADER_LEN as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&handle.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out
    }

    /// A section with an inline record, a thumbnail and a record paged over
    /// two blob segments. `with_data_index` adds the data index that lists
    /// the records (without the stale one).
    fn section(with_data_index: bool) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let inline = sab(40);
        let large = sab(300);
        let (first, second) = large.split_at(200);

        // Data segment: four record headers (80 bytes), so the data area
        // starts at 48 + 80 = 128 = 8 * 16.
        let mut records = Vec::new();
        let mut offsets = Vec::new();
        for payload in [&inline[..], &b"\x89PNG\r\n"[..]] {
            offsets.push(records.len() as u32);
            records.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            records.extend_from_slice(payload);
        }
        offsets.push(records.len() as u32);
        records.extend_from_slice(&BLOB_REFERENCE.to_le_bytes());
        records.extend_from_slice(&(large.len() as u64).to_le_bytes());
        records.extend_from_slice(&2u32.to_le_bytes());
        records.extend_from_slice(&48u32.to_le_bytes());
        records.extend_from_slice(&(first.len() as u32).to_le_bytes());
        records.extend_from_slice(&(second.len() as u32).to_le_bytes());
        records.extend_from_slice(&[0u8; 8]);
        for (number, page) in [(3u32, first), (4u32, second)] {
            records.extend_from_slice(&number.to_le_bytes());
            records.extend_from_slice(&(page.len() as u32).to_le_bytes());
        }
        // A record of an earlier save that the data index no longer lists.
        offsets.push(records.len() as u32);
        let stale = sab(7);
        records.extend_from_slice(&(stale.len() as u32).to_le_bytes());
        records.extend_from_slice(&stale);

        let mut body = Vec::new();
        for (handle, offset) in [0x2A_u64, 0x2B, 0x2C, 0x2A].into_iter().zip(&offsets) {
            body.extend_from_slice(&record_header(handle, *offset));
        }
        body.extend_from_slice(&records);
        let data_segment = segment(b"_data_", 2, &body, 8);

        let blob = |number: u32, index: u32, start: u64, page: &[u8]| {
            let mut body = (large.len() as u64).to_le_bytes().to_vec();
            body.extend_from_slice(&start.to_le_bytes());
            body.extend_from_slice(&index.to_le_bytes());
            body.extend_from_slice(&2u32.to_le_bytes());
            body.extend_from_slice(&(page.len() as u64).to_le_bytes());
            body.extend_from_slice(page);
            segment(b"blob01", number, &body, 0)
        };
        let blobs = [blob(3, 0, 0, first), blob(4, 1, first.len() as u64, second)];

        let mut index_body = 3u32.to_le_bytes().to_vec();
        index_body.extend_from_slice(&0u32.to_le_bytes());
        for header in 0..3u32 {
            index_body.extend_from_slice(&2u32.to_le_bytes());
            index_body.extend_from_slice(&(header * RECORD_HEADER_LEN as u32).to_le_bytes());
            index_body.extend_from_slice(&5u32.to_le_bytes());
        }
        let data_index = segment(b"datidx", 5, &index_body, 0);

        // Segment numbers: 1 = segment index, 2 = data, 3 and 4 = blob pages,
        // 5 = data index. The data index lies in front of the blob pages.
        let header_len = 128;
        let index_len = (SEGMENT_HEADER_LEN + 6 * 12).next_multiple_of(64);
        let mut parts = vec![(2usize, &data_segment)];
        if with_data_index {
            parts.push((5, &data_index));
        }
        parts.push((3, &blobs[0]));
        parts.push((4, &blobs[1]));
        let mut offsets = vec![(0usize, 0usize); 6];
        offsets[1] = (header_len, index_len);
        let mut cursor = header_len + index_len;
        for (number, part) in &parts {
            offsets[*number] = (cursor, part.len());
            cursor += part.len();
        }
        let mut index_body = Vec::new();
        for (offset, size) in &offsets {
            index_body.extend_from_slice(&(*offset as u64).to_le_bytes());
            index_body.extend_from_slice(&(*size as u32).to_le_bytes());
        }

        let mut out = b"jard".to_vec();
        out.resize(header_len, 0);
        out[24..28].copy_from_slice(&(header_len as u32).to_le_bytes());
        out[32..36].copy_from_slice(&6u32.to_le_bytes());
        out[40..44].copy_from_slice(&5u32.to_le_bytes());
        out.extend_from_slice(&segment(b"segidx", 1, &index_body, 0));
        for (_number, part) in parts {
            out.extend_from_slice(part);
        }
        (out, inline, large)
    }

    #[test]
    fn records_are_found_by_handle() {
        let (bytes, inline, large) = section(true);
        let found = acis_data_by_handle(&bytes);
        assert_eq!(found.len(), 2);
        assert_eq!(found[&0x2A], inline);
        assert_eq!(found[&0x2C], large);
    }

    #[test]
    fn without_a_data_index_every_record_header_is_read() {
        let (bytes, _inline, large) = section(false);
        let found = acis_data_by_handle(&bytes);
        // The stale record of the same handle comes last and wins: without the
        // index there is nothing that tells the two apart.
        assert_eq!(found.len(), 2);
        assert_eq!(found[&0x2A], sab(7));
        assert_eq!(found[&0x2C], large);
    }

    #[test]
    fn damaged_sections_yield_what_can_be_read() {
        assert!(acis_data_by_handle(b"").is_empty());
        assert!(acis_data_by_handle(b"jard").is_empty());
        assert!(acis_data_by_handle(&[0u8; 256]).is_empty());
        let (bytes, inline, _large) = section(true);
        // Cut inside the second blob page: the paged record is dropped.
        let cut = &bytes[..bytes.len() - 100];
        let found = acis_data_by_handle(cut);
        assert_eq!(found.len(), 1);
        assert_eq!(found[&0x2A], inline);
        // Every prefix is read without a panic.
        for length in (0..bytes.len()).step_by(7) {
            let _ = acis_data_by_handle(&bytes[..length]);
        }
        // A segment index that claims more entries than the section holds.
        let mut wrong = bytes.clone();
        wrong[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(acis_data_by_handle(&wrong).is_empty());
    }
}
