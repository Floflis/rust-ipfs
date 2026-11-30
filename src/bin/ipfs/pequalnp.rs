//! Streaming pequalnpHash support for native Rust-IPFS imports.
//!
//! The operational IPFS UnixFS CID remains BLAKE3-based. This module computes
//! a second, whole-file pequalnpHash CID without buffering the complete file.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, ensure};
use ipld_core::cid::Cid;
use multibase::{Base, encode as encode_multibase};
use multihash::Multihash;
use sha3::{Digest as Sha3Digest, Sha3_512};
use skein::{Digest as SkeinDigest, Skein1024_1024, Skein256_256, Skein512_512};

const RAW_CODEC: u64 = 0x55;
const DOMAIN: &[u8] = b"pequalnpHash";
const FRAME_VERSION: u8 = 1;
/// The context is part of the canonical frame and therefore part of the CID.
pub const IPFS_FILE_CONTEXT: &[u8] = b"ipfs/unixfs-file/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    H1,
    H2,
    H3,
}

impl Variant {
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        match value {
            "h1" | "1" => Ok(Self::H1),
            "h2" | "2" => Ok(Self::H2),
            "h3" | "3" => Ok(Self::H3),
            _ => anyhow::bail!("unknown pequalnpHash profile {value:?}; use h1, h2, or h3"),
        }
    }

    pub fn multihash_code(self) -> u64 {
        match self {
            Self::H1 => 0x310241,
            Self::H2 => 0x310242,
            Self::H3 => 0x310243,
        }
    }

    pub fn digest_len(self) -> usize {
        match self {
            Self::H1 => 64,
            Self::H2 => 160,
            Self::H3 => 224,
        }
    }

    fn marker(self) -> u8 {
        match self {
            Self::H1 => 1,
            Self::H2 => 2,
            Self::H3 => 3,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::H1 => "h1",
            Self::H2 => "h2",
            Self::H3 => "h3",
        }
    }
}

fn encode_varint(mut value: u64, output: &mut Vec<u8>) {
    while value >= 0x80 {
        output.push((value as u8) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

enum Components {
    H1 {
        blake3: blake3::Hasher,
        skein: Skein256_256,
    },
    H2 {
        blake3: blake3::Hasher,
        skein: Skein512_512,
        sha3: Sha3_512,
    },
    H3 {
        blake3: blake3::Hasher,
        sha3: Sha3_512,
        skein: Skein1024_1024,
    },
}

/// Incremental implementation of the canonical pequalnpHash frame v1.
pub struct StreamHasher {
    components: Components,
    raw_blake3: blake3::Hasher,
    bytes_seen: u64,
    expected_len: u64,
    variant: Variant,
}

impl StreamHasher {
    pub fn new(variant: Variant, expected_len: u64) -> anyhow::Result<Self> {
        let mut prefix = Vec::with_capacity(DOMAIN.len() + IPFS_FILE_CONTEXT.len() + 32);
        prefix.extend_from_slice(DOMAIN);
        prefix.push(FRAME_VERSION);
        prefix.push(variant.marker());
        prefix.push(0); // deterministic mode
        prefix.extend_from_slice(&(IPFS_FILE_CONTEXT.len() as u32).to_be_bytes());
        prefix.extend_from_slice(IPFS_FILE_CONTEXT);
        prefix.extend_from_slice(&0u32.to_be_bytes()); // empty salt
        prefix.extend_from_slice(&0u32.to_be_bytes()); // empty nonce
        prefix.extend_from_slice(&expected_len.to_be_bytes());

        let components = match variant {
            Variant::H1 => {
                let mut blake3 = blake3::Hasher::new();
                blake3.update(&prefix);
                let mut skein = Skein256_256::new();
                skein.update(&prefix);
                Components::H1 { blake3, skein }
            }
            Variant::H2 => {
                let mut blake3 = blake3::Hasher::new();
                blake3.update(&prefix);
                let mut skein = Skein512_512::new();
                skein.update(&prefix);
                let mut sha3 = Sha3_512::new();
                sha3.update(&prefix);
                Components::H2 { blake3, skein, sha3 }
            }
            Variant::H3 => {
                let mut blake3 = blake3::Hasher::new();
                blake3.update(&prefix);
                let mut sha3 = Sha3_512::new();
                sha3.update(&prefix);
                let mut skein = Skein1024_1024::new();
                skein.update(&prefix);
                Components::H3 { blake3, sha3, skein }
            }
        };

        Ok(Self {
            components,
            raw_blake3: blake3::Hasher::new(),
            bytes_seen: 0,
            expected_len,
            variant,
        })
    }

    pub fn update(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.bytes_seen = self
            .bytes_seen
            .checked_add(bytes.len() as u64)
            .context("input length overflow while hashing")?;
        ensure!(
            self.bytes_seen <= self.expected_len,
            "input grew while it was being hashed"
        );

        self.raw_blake3.update(bytes);
        match &mut self.components {
            Components::H1 { blake3, skein } => {
                blake3.update(bytes);
                skein.update(bytes);
            }
            Components::H2 { blake3, skein, sha3 } => {
                blake3.update(bytes);
                skein.update(bytes);
                sha3.update(bytes);
            }
            Components::H3 { blake3, sha3, skein } => {
                blake3.update(bytes);
                sha3.update(bytes);
                skein.update(bytes);
            }
        }
        Ok(())
    }

    pub fn finalize(self) -> anyhow::Result<(Cid, String)> {
        ensure!(
            self.bytes_seen == self.expected_len,
            "input length changed while hashing: expected {} bytes, read {}",
            self.expected_len,
            self.bytes_seen
        );

        let mut digest = Vec::with_capacity(self.variant.digest_len());
        match self.components {
            Components::H1 { blake3, skein } => {
                digest.extend_from_slice(blake3.finalize().as_bytes());
                digest.extend_from_slice(&skein.finalize());
            }
            Components::H2 { blake3, skein, sha3 } => {
                digest.extend_from_slice(blake3.finalize().as_bytes());
                digest.extend_from_slice(&skein.finalize());
                digest.extend_from_slice(&sha3.finalize());
            }
            Components::H3 { blake3, sha3, skein } => {
                digest.extend_from_slice(blake3.finalize().as_bytes());
                digest.extend_from_slice(&sha3.finalize());
                digest.extend_from_slice(&skein.finalize());
            }
        }

        ensure!(digest.len() == self.variant.digest_len(), "invalid pequalnpHash digest length");
        // ipld_core::cid::Cid is CidGeneric<64>; H2 and H3 exceed that
        // in-memory digest limit. Encode the full CIDv1 envelope directly so
        // the complete experimental digest is preserved without truncation.
        let mut full_cid_bytes = Vec::with_capacity(16 + digest.len());
        encode_varint(1, &mut full_cid_bytes); // CIDv1
        encode_varint(RAW_CODEC, &mut full_cid_bytes);
        encode_varint(self.variant.multihash_code(), &mut full_cid_bytes);
        encode_varint(digest.len() as u64, &mut full_cid_bytes);
        full_cid_bytes.extend_from_slice(&digest);
        let full_cid = encode_multibase(Base::Base32Lower, full_cid_bytes);

        let raw_digest = self.raw_blake3.finalize();
        let raw_mh = Multihash::<64>::wrap(0x1e, raw_digest.as_bytes())
            .context("cannot encode raw BLAKE3 multihash")?;
        let raw_cid = Cid::new_v1(RAW_CODEC, raw_mh);

        Ok((raw_cid, full_cid))
    }
}

/// Hash a file incrementally. Memory use is bounded by the fixed read buffer.
pub fn hash_file(path: &Path, variant: Variant) -> anyhow::Result<(Cid, String, u64)> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("cannot inspect {}", path.display()))?;
    ensure!(metadata.is_file(), "pequalnpHash input must be a regular file");

    let expected_len = metadata.len();
    let mut hasher = StreamHasher::new(variant, expected_len)?;
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let mut buffer = [0u8; 128 * 1024];

    loop {
        let read = file.read(&mut buffer)
            .with_context(|| format!("cannot read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read])?;
    }

    let (raw_blake3_cid, full_pequalnp_cid) = hasher.finalize()?;
    Ok((raw_blake3_cid, full_pequalnp_cid, expected_len))
}

/// Stable datastore key for the secondary identity record.
pub fn binding_key(unixfs_root: &Cid, variant: Variant) -> Vec<u8> {
    let mut key = b"/pequalnphash/v1/unixfs-root/".to_vec();
    key.extend_from_slice(&unixfs_root.to_bytes());
    key.push(b'/');
    key.extend_from_slice(variant.as_str().as_bytes());
    key
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct BindingRecord {
    pub schema: u8,
    pub profile: String,
    pub context: String,
    pub unixfs_root_cid: String,
    pub raw_blake3_cid: String,
    pub pequalnp_cid: String,
    pub payload_size: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipld_core::cid::Version;
    use std::io::Cursor;

    fn decode_varint(input: &[u8], offset: &mut usize) -> anyhow::Result<u64> {
        let mut value = 0u64;
        let mut shift = 0;
        loop {
            let byte = *input.get(*offset).context("truncated test varint")?;
            *offset += 1;
            value |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 { return Ok(value); }
            shift += 7;
        }
    }

    fn stream_hash(data: &[u8], variant: Variant, chunk_size: usize) -> (Cid, String) {
        let mut hasher = StreamHasher::new(variant, data.len() as u64).unwrap();
        let mut reader = Cursor::new(data);
        let mut buffer = vec![0u8; chunk_size.max(1)];
        loop {
            let count = reader.read(&mut buffer).unwrap();
            if count == 0 { break; }
            hasher.update(&buffer[..count]).unwrap();
        }
        hasher.finalize().unwrap()
    }

    #[test]
    fn streaming_hash_is_independent_of_read_chunk_size() {
        let data = b"Floflis rust-ipfs pequalnpHash secondary identity";
        for variant in [Variant::H1, Variant::H2, Variant::H3] {
            assert_eq!(stream_hash(data, variant, 1), stream_hash(data, variant, 17));
            assert_eq!(stream_hash(data, variant, 17), stream_hash(data, variant, 4096));
        }
    }

    #[test]
    fn streaming_hash_matches_reference_implementation_for_all_variants() {
        let data = b"reference compatibility across arbitrary input chunk boundaries";
        for variant in [Variant::H1, Variant::H2, Variant::H3] {
            let reference_variant = match variant {
                Variant::H1 => pequalnphash::Variant::Hash1,
                Variant::H2 => pequalnphash::Variant::Hash2,
                Variant::H3 => pequalnphash::Variant::Hash3,
            };
            let input = pequalnphash::Input {
                context: IPFS_FILE_CONTEXT,
                payload: data,
                ..Default::default()
            };
            let expected = pequalnphash::digest(
                reference_variant,
                pequalnphash::Mode::Deterministic,
                &input,
            ).unwrap();
            let (_, actual_cid) = stream_hash(data, variant, 7);
            let expected_cid_bytes = pequalnphash::encode_cidv1_raw(reference_variant, &expected).unwrap();
            let (_, actual_cid_bytes) = multibase::decode(&actual_cid).unwrap();
            assert_eq!(actual_cid_bytes, expected_cid_bytes);
        }
    }

    #[test]
    fn empty_file_has_valid_cidv1_identities() {
        for variant in [Variant::H1, Variant::H2, Variant::H3] {
            let (raw, full) = stream_hash(b"", variant, 64);
            assert_eq!(raw.version(), Version::V1);
            assert_eq!(raw.codec(), RAW_CODEC);
            assert_eq!(raw.hash().code(), 0x1e);
            let (_, full_bytes) = multibase::decode(&full).unwrap();
            assert_eq!(&full_bytes[..2], &[0x01, 0x55]);
            let mut offset = 2;
            assert_eq!(decode_varint(&full_bytes, &mut offset).unwrap(), variant.multihash_code());
            assert_eq!(decode_varint(&full_bytes, &mut offset).unwrap(), variant.digest_len() as u64);
            assert_eq!(full_bytes.len() - offset, variant.digest_len());
        }
    }
}
