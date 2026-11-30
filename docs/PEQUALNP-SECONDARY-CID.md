# 🌈 BLAKE3 operational CIDs with preserved pequalnpHash identities

**Status:** experimental native CLI implementation on the `feat/pequalnp-secondary-cid` branch. The implementation has not yet passed CI or interoperability testing.

## 🌈 Design

Rust-IPFS keeps BLAKE3 as the operational Multihash for its UnixFS DAG. It additionally computes and stores a complete pequalnpHash CIDv1 for the whole file.

One import therefore has three identifiers:

| Identifier | Scope | Purpose |
|---|---|---|
| UnixFS root CID | UnixFS DAG root block | Normal `/ipfs/<cid>` path |
| Raw BLAKE3 CID | Complete file byte stream | Whole-blob identity compatible with Iroh's BLAKE3 hash model |
| Full pequalnpHash CID | Complete file byte stream, canonical frame v1 | Secondary identity retained for later verification |

For files larger than one UnixFS chunk, the UnixFS root is generally a DAG-PB node CID, not the raw whole-file BLAKE3 CID. These identifiers must not be conflated.

## 🌈 CLI

Create the binding during a normal persistent import:

```bash
ipfs add --hash blake3 --pequalnp-hash h1 ./asset.bin
ipfs add --hash blake3 --pequalnp-hash h2 ./asset.bin
ipfs add --hash blake3 --pequalnp-hash h3 ./asset.bin
```

Inspect the locally stored record:

```bash
ipfs pequalnp get <unixfs-root-cid>
```

Verify a retrieved file against the stored record:

```bash
ipfs pequalnp verify <unixfs-root-cid> ./retrieved-file.bin
```

The option is opt-in and requires `--hash blake3`. It cannot be combined with `--only-hash`, because the feature promises to preserve a record in the repository datastore. For recursive imports, each file's UnixFS root receives its own binding; the enclosing directory root does not receive a whole-directory pequalnpHash record.

## 🌈 Canonical pequalnpHash input

The implementation uses the existing pequalnpHash frame v1 layout:

- Domain: `pequalnpHash`
- Frame version: `1`
- Variant marker: H1 = 1, H2 = 2, H3 = 3
- Mode: deterministic (0)
- Context: `ipfs/unixfs-file/v1`
- Salt: empty
- Nonce: empty
- Payload length: exact file length as unsigned 64-bit big-endian
- Payload: exact file bytes, in order

The component algorithms process this same framed byte stream and their outputs are concatenated in the normative order:

- H1: BLAKE3-256 || Skein-256-256
- H2: BLAKE3-256 || Skein-512-512 || SHA3-512
- H3: BLAKE3-256 || SHA3-512 || Skein-1024-1024

The separate raw BLAKE3 CID hashes the unframed file bytes, as required for the raw whole-file identity.

The streaming implementation uses a fixed 128 KiB read buffer. It does not allocate a buffer proportional to the file size. It checks that the number of bytes read matches the file length observed before hashing.

## 🌈 Datastore record

The record is stored under a deterministic key derived from the UnixFS root CID:

`/pequalnphash/v1/unixfs-root/<binary CID bytes>/<profile>`

The profile suffix allows H1, H2 and H3 records to coexist for the same UnixFS root CID. The JSON value contains:

- schema version;
- selected H1/H2/H3 profile;
- canonical context;
- UnixFS root CID;
- raw BLAKE3 CID;
- full pequalnpHash CID;
- payload byte length.

The complete H1/H2/H3 CID is stored as a canonical base32 multibase string. This is deliberate: the current `ipld_core::cid::Cid` alias is `CidGeneric<64>`, so it cannot represent the 160-byte H2 or 224-byte H3 digest in memory. Rust-IPFS does not attempt to parse these secondary identifiers as operational blockstore CIDs; it preserves their complete CIDv1 bytes in the record.

The association is local repository metadata. It is not automatically embedded in the UnixFS DAG, replicated through Bitswap, exported as a portable signed manifest, or authenticated for remote consumers. A future portable format should sign or otherwise authenticate the association before accepting it from an untrusted source.

## 🌈 Verification

`ipfs pequalnp verify`:

1. loads the local binding by UnixFS root CID;
2. recomputes the raw BLAKE3 CID over the supplied file;
3. recomputes the complete H1/H2/H3 digest and CID using the stored profile;
4. checks the payload length;
5. rebuilds the UnixFS root in hash-only mode using the fixed profile (CIDv1, BLAKE3, 256 KiB chunks, raw leaves, no UnixFS metadata);
6. succeeds only when all identifiers match the stored record.

This is a verification of a local record and the supplied bytes. It does not establish authorship, authorization, freshness, or trust in a remote publisher.

## 🌈 Important limitations

- The pequalnpHash Multihash codes `0x310241`, `0x310242`, and `0x310243` are experimental and not registered standards.
- The complete pequalnpHash CID is a secondary identity. The UnixFS blockstore continues to use BLAKE3 CIDs for operational block addressing.
- The record is stored in the local datastore and is not automatically available to other nodes.
- No signed portable binding format is implemented yet.
- The CLI currently applies this feature to individual regular files. Recursive directory imports store records for each file, not the directory tree as a whole.
- The feature performs an additional full read to compute pequalnpHash and another hash-only UnixFS pass to ensure that the source file did not change between import and secondary hashing.
- Performance and memory behavior still need CI and benchmark validation on desktop, ARM64 and WASM targets. The native CLI itself is excluded from WASM builds.

## 🌈 Next validation steps

- Run `cargo fmt --all -- --check`.
- Run `cargo test --workspace` and `cargo clippy --all-targets --workspace -- -D warnings`.
- Add fixed cross-implementation vectors matching the pequalnpHash reference crate for all variants.
- Test empty, tiny, 256 KiB boundary, multi-chunk and large files.
- Test retrieval, restart persistence and verification after reopening the repository.
- Decide on a signed/exportable binding format before sharing these records between peers.
