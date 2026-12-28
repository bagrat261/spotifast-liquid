#!/usr/bin/env python3
"""Sign and verify checksums.txt with raw Ed25519 for fastframe-update.

Usage:
    python packaging/windows/sign_checksums.py \
        --sign dist/checksums.txt \
        --public-key assets/update-public-key.hex \
        --key-env LIQUID_UPDATE_SIGNING_KEY

The signature written to `<checksums.txt>.sig` is the raw 64-byte Ed25519
signature (not Ed25519ph) over the exact bytes of `checksums.txt`.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import sys
from pathlib import Path

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import (
    Ed25519PrivateKey,
    Ed25519PublicKey,
)
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat


def decode_hex_32(value: str, label: str) -> bytes:
    cleaned = value.strip()
    if len(cleaned) != 64 or not cleaned.isascii():
        raise ValueError(f"{label} must be exactly 64 hexadecimal characters")
    try:
        raw = bytes.fromhex(cleaned)
    except ValueError as exc:
        raise ValueError(f"{label} is not valid hexadecimal") from exc
    if len(raw) != 32:
        raise ValueError(f"{label} must decode to exactly 32 bytes")
    return raw


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_manifest_files(manifest_path: Path, manifest_bytes: bytes) -> int:
    try:
        text = manifest_bytes.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError(f"{manifest_path} is not valid UTF-8") from exc

    if text.startswith("\ufeff"):
        raise ValueError(f"{manifest_path} must not contain a UTF-8 BOM")
    if "\r" in text:
        raise ValueError(f"{manifest_path} must use LF line endings")

    base_dir = manifest_path.parent
    seen: set[str] = set()
    lines = [line for line in text.splitlines() if line]
    if not lines:
        raise ValueError(f"{manifest_path} contains no checksum entries")

    for lineno, line in enumerate(lines, start=1):
        parts = line.split()
        if len(parts) != 2:
            raise ValueError(f"{manifest_path}:{lineno}: expected '<sha256>  <filename>'")
        expected_digest, raw_name = parts
        name = raw_name.lstrip("*")
        if (
            len(expected_digest) != 64
            or not expected_digest.isascii()
            or not all(ch in "0123456789abcdefABCDEF" for ch in expected_digest)
        ):
            raise ValueError(f"{manifest_path}:{lineno}: invalid SHA-256 digest")
        if "/" in name or "\\" in name or name in ("", ".", ".."):
            raise ValueError(f"{manifest_path}:{lineno}: unsafe filename '{raw_name}'")
        if name in seen:
            raise ValueError(f"{manifest_path}:{lineno}: duplicate entry for '{name}'")
        seen.add(name)

        target = base_dir / name
        if not target.is_file():
            raise FileNotFoundError(f"Listed artifact not found: {target}")
        actual_digest = sha256_file(target)
        if actual_digest.lower() != expected_digest.lower():
            raise ValueError(
                f"SHA-256 mismatch for {name}: expected {expected_digest.lower()}, "
                f"got {actual_digest.lower()}"
            )

    return len(seen)


def main() -> int:
    parser = argparse.ArgumentParser(description="Sign checksums.txt with Ed25519.")
    parser.add_argument(
        "--sign",
        required=True,
        type=Path,
        help="Path to checksums.txt to sign (writes <path>.sig alongside it).",
    )
    parser.add_argument(
        "--public-key",
        required=True,
        type=Path,
        help="Path to 64-char hex Ed25519 public key file (assets/update-public-key.hex).",
    )
    parser.add_argument(
        "--key-env",
        default="LIQUID_UPDATE_SIGNING_KEY",
        help="Environment variable holding the 64-char hex Ed25519 private seed.",
    )
    args = parser.parse_args()

    manifest_path: Path = args.sign
    public_key_path: Path = args.public_key
    key_env: str = args.key_env

    if not manifest_path.is_file():
        print(f"error: manifest not found: {manifest_path}", file=sys.stderr)
        return 1
    if not public_key_path.is_file():
        print(f"error: public key file not found: {public_key_path}", file=sys.stderr)
        return 1

    raw_seed_hex = os.environ.get(key_env)
    if not raw_seed_hex:
        print(f"error: environment variable {key_env} is not set", file=sys.stderr)
        return 1

    try:
        expected_pub_bytes = decode_hex_32(
            public_key_path.read_text(encoding="utf-8"),
            str(public_key_path),
        )
        expected_pub = Ed25519PublicKey.from_public_bytes(expected_pub_bytes)
        seed_bytes = decode_hex_32(raw_seed_hex, f"${key_env}")
        private_key = Ed25519PrivateKey.from_private_bytes(seed_bytes)
        derived_pub_bytes = private_key.public_key().public_bytes(
            Encoding.Raw, PublicFormat.Raw
        )
        if derived_pub_bytes != expected_pub_bytes:
            raise ValueError(
                f"Public key derived from ${key_env} does not match {public_key_path}"
            )

        manifest_bytes = manifest_path.read_bytes()
        count = verify_manifest_files(manifest_path, manifest_bytes)

        signature = private_key.sign(manifest_bytes)
        if len(signature) != 64:
            raise ValueError(f"Expected 64-byte Ed25519 signature, got {len(signature)}")

        sig_path = manifest_path.with_name(f"{manifest_path.name}.sig")
        sig_path.write_bytes(signature)

        # Immediately re-read both files and verify the raw signature.
        reread_manifest = manifest_path.read_bytes()
        reread_sig = sig_path.read_bytes()
        if len(reread_sig) != 64:
            raise ValueError(f"Written signature {sig_path} is {len(reread_sig)} bytes, expected 64")
        expected_pub.verify(reread_sig, reread_manifest)
    except (InvalidSignature, OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(f"Verified {count} artifact checksum(s) and signed {sig_path} (64-byte Ed25519).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
