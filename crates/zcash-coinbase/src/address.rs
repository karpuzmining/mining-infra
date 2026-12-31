//! Transparent Zcash address decoding for coinbase payout scripts.
//!
//! Solo mining pays a configured `t1`/`t3` (mainnet) or `tm`/`t2` (testnet)
//! address. Shielded and unified addresses are rejected: this path only writes
//! a legacy transparent scriptPubKey.

use sha2::{Digest, Sha256};
use thiserror::Error;

const B58_ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Mainnet P2PKH (`t1`).
const MAINNET_P2PKH: [u8; 2] = [0x1C, 0xB8];
/// Mainnet P2SH (`t3`).
const MAINNET_P2SH: [u8; 2] = [0x1C, 0xBD];
/// Testnet P2PKH (`tm`).
const TESTNET_P2PKH: [u8; 2] = [0x1D, 0x25];
/// Testnet P2SH (`t2`).
const TESTNET_P2SH: [u8; 2] = [0x1C, 0xBA];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AddressError {
    #[error("payout address is empty")]
    Empty,
    #[error("invalid base58 character in payout address")]
    InvalidBase58,
    #[error("payout address checksum mismatch")]
    BadChecksum,
    #[error("payout address has unexpected length")]
    BadLength,
    #[error("unsupported payout address prefix")]
    UnsupportedPrefix,
}

/// Decode a transparent address into the scriptPubKey a coinbase output uses.
pub fn script_for_transparent_address(address: &str) -> Result<Vec<u8>, AddressError> {
    let address = address.trim();
    if address.is_empty() {
        return Err(AddressError::Empty);
    }

    let payload = base58check_decode(address)?;
    if payload.len() != 22 {
        return Err(AddressError::BadLength);
    }

    let prefix = [payload[0], payload[1]];
    let hash = &payload[2..];
    match prefix {
        MAINNET_P2PKH | TESTNET_P2PKH => Ok(p2pkh_script(hash)),
        MAINNET_P2SH | TESTNET_P2SH => Ok(p2sh_script(hash)),
        _ => Err(AddressError::UnsupportedPrefix),
    }
}

fn p2pkh_script(hash: &[u8]) -> Vec<u8> {
    let mut script = Vec::with_capacity(25);
    script.extend_from_slice(&[0x76, 0xa9, 0x14]);
    script.extend_from_slice(hash);
    script.extend_from_slice(&[0x88, 0xac]);
    script
}

fn p2sh_script(hash: &[u8]) -> Vec<u8> {
    let mut script = Vec::with_capacity(23);
    script.extend_from_slice(&[0xa9, 0x14]);
    script.extend_from_slice(hash);
    script.push(0x87);
    script
}

fn base58check_decode(input: &str) -> Result<Vec<u8>, AddressError> {
    let mut bytes = base58_decode(input)?;
    if bytes.len() < 5 {
        return Err(AddressError::BadLength);
    }
    let checksum_at = bytes.len() - 4;
    let (payload, checksum) = bytes.split_at(checksum_at);
    let expected = sha256d(payload);
    if checksum != &expected[..4] {
        return Err(AddressError::BadChecksum);
    }
    bytes.truncate(checksum_at);
    Ok(bytes)
}

fn sha256d(data: &[u8]) -> [u8; 32] {
    let first = Sha256::digest(data);
    let second = Sha256::digest(first);
    let mut out = [0u8; 32];
    out.copy_from_slice(&second);
    out
}

fn base58_decode(input: &str) -> Result<Vec<u8>, AddressError> {
    let mut acc: Vec<u8> = vec![0];
    for ch in input.bytes() {
        let Some(value) = B58_ALPHABET.iter().position(|&c| c == ch) else {
            return Err(AddressError::InvalidBase58);
        };
        let mut carry = value as u32;
        for byte in acc.iter_mut().rev() {
            carry += u32::from(*byte) * 58;
            *byte = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            acc.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }

    let leading_zeros = input.bytes().take_while(|&c| c == b'1').count();
    let first_nonzero = acc.iter().position(|&b| b != 0).unwrap_or(acc.len());
    let mut decoded = vec![0u8; leading_zeros];
    decoded.extend_from_slice(&acc[first_nonzero..]);
    Ok(decoded)
}

#[cfg(test)]
pub(crate) fn encode_transparent_address(prefix: [u8; 2], hash: [u8; 20]) -> String {
    let mut payload = Vec::with_capacity(26);
    payload.extend_from_slice(&prefix);
    payload.extend_from_slice(&hash);
    let checksum = sha256d(&payload);
    payload.extend_from_slice(&checksum[..4]);
    base58_encode(&payload)
}

#[cfg(test)]
fn base58_encode(data: &[u8]) -> String {
    let mut digits = vec![0u8];
    for &byte in data {
        let mut carry = u32::from(byte);
        for digit in digits.iter_mut().rev() {
            carry += u32::from(*digit) << 8;
            *digit = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.insert(0, (carry % 58) as u8);
            carry /= 58;
        }
    }
    let leading_zeros = data.iter().take_while(|&&b| b == 0).count();
    let mut out = "1".repeat(leading_zeros);
    let start = digits.iter().position(|&d| d != 0).unwrap_or(digits.len());
    for digit in &digits[start..] {
        out.push(B58_ALPHABET[*digit as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mainnet_p2pkh_decodes_to_p2pkh_script() {
        let hash = [0x11; 20];
        let address = encode_transparent_address(MAINNET_P2PKH, hash);
        assert!(address.starts_with("t1"), "synthetic t1 address: {address}");
        let script = script_for_transparent_address(&address).unwrap();
        assert_eq!(&script[..3], &[0x76, 0xa9, 0x14]);
        assert_eq!(&script[3..23], &hash);
        assert_eq!(&script[23..], &[0x88, 0xac]);
    }

    #[test]
    fn mainnet_p2sh_decodes_to_p2sh_script() {
        let hash = [0x22; 20];
        let address = encode_transparent_address(MAINNET_P2SH, hash);
        assert!(address.starts_with("t3"), "synthetic t3 address: {address}");
        let script = script_for_transparent_address(&address).unwrap();
        assert_eq!(&script[..2], &[0xa9, 0x14]);
        assert_eq!(&script[2..22], &hash);
        assert_eq!(script[22], 0x87);
    }

    #[test]
    fn testnet_prefixes_are_accepted() {
        let tm = encode_transparent_address(TESTNET_P2PKH, [0x33; 20]);
        let t2 = encode_transparent_address(TESTNET_P2SH, [0x44; 20]);
        assert!(script_for_transparent_address(&tm).is_ok());
        assert!(script_for_transparent_address(&t2).is_ok());
    }

    #[test]
    fn rejects_bad_checksum_and_shielded_prefix() {
        let mut address = encode_transparent_address(MAINNET_P2PKH, [0x11; 20]);
        address.replace_range(address.len() - 1.., "1");
        assert_eq!(
            script_for_transparent_address(&address),
            Err(AddressError::BadChecksum)
        );
        assert_eq!(
            script_for_transparent_address("zs1syntheticshieldedaddressnotvalid000"),
            Err(AddressError::InvalidBase58)
        );
        assert_eq!(script_for_transparent_address(""), Err(AddressError::Empty));
    }
}
