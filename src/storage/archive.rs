//! Lossless, bounded archive blocks. Individual event checksums are retained.

use std::io::{Read, Write};

use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(super) const BLOCK_EVENTS: usize = 16;
const MAX_BLOCK_BYTES: usize = 8 * 1024 * 1024;

pub(super) const SCHEMA: &str = "CREATE TABLE event_archives (
    first_sequence INTEGER PRIMARY KEY CHECK (first_sequence > 0),
    last_sequence INTEGER NOT NULL CHECK (last_sequence >= first_sequence),
    event_count INTEGER NOT NULL CHECK (event_count > 0 AND event_count <= 16),
    payload BLOB NOT NULL,
    digest BLOB NOT NULL CHECK (length(digest) = 32)
) STRICT;";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub sequence: i64,
    pub kind: String,
    pub payload: Vec<u8>,
    pub digest: Vec<u8>,
}

pub(super) struct Block {
    pub first: i64,
    pub last: i64,
    pub count: usize,
    pub payload: Vec<u8>,
    pub digest: Vec<u8>,
}

impl Block {
    pub fn encode(records: &[Record]) -> Result<Self> {
        ensure!(
            !records.is_empty() && records.len() <= BLOCK_EVENTS,
            "invalid archive event count"
        );
        let bytes = serde_json::to_vec(records)?;
        ensure!(
            bytes.len() <= MAX_BLOCK_BYTES,
            "archive block exceeds size limit"
        );
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&bytes)?;
        let payload = encoder.finish()?;
        let first = records[0].sequence;
        let last = records[records.len() - 1].sequence;
        let count = records.len();
        let digest = checksum(first, last, count, &payload);
        Ok(Self {
            first,
            last,
            count,
            payload,
            digest,
        })
    }

    pub fn decode(&self) -> Result<Vec<Record>> {
        ensure!(
            self.first > 0
                && self.last >= self.first
                && self.count > 0
                && self.count <= BLOCK_EVENTS
                && self.last - self.first == self.count as i64 - 1,
            "invalid archive range {}..={}",
            self.first,
            self.last
        );
        ensure!(
            self.payload.len() <= MAX_BLOCK_BYTES,
            "compressed archive exceeds size limit"
        );
        ensure!(
            checksum(self.first, self.last, self.count, &self.payload) == self.digest,
            "archive checksum mismatch at sequence {}",
            self.first
        );
        let mut decoder = GzDecoder::new(self.payload.as_slice()).take(MAX_BLOCK_BYTES as u64 + 1);
        let mut bytes = Vec::new();
        decoder
            .read_to_end(&mut bytes)
            .context("decompress event archive")?;
        ensure!(
            bytes.len() <= MAX_BLOCK_BYTES,
            "decompressed archive exceeds size limit"
        );
        let records: Vec<Record> =
            serde_json::from_slice(&bytes).context("decode event archive")?;
        ensure!(records.len() == self.count, "archive event count mismatch");
        for (offset, record) in records.iter().enumerate() {
            ensure!(
                record.sequence == self.first + offset as i64,
                "archive sequence gap"
            );
        }
        Ok(records)
    }
}

fn checksum(first: i64, last: i64, count: usize, bytes: &[u8]) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(b"limora-archive-v1");
    hash.update(first.to_le_bytes());
    hash.update(last.to_le_bytes());
    hash.update((count as u64).to_le_bytes());
    hash.update(bytes);
    hash.finalize().to_vec()
}
