//! Solo-mode template rewrite.
//!
//! The local node supplies a coinbase that already contains the protocol
//! funding streams. Solo mode retargets the miner share to the operator
//! address and recomputes the header commitments that depend on the coinbase.

use sha2::{Digest, Sha256};
use zcash_coinbase::payout::rewrite_miner_payout;
use zcash_coinbase::versioned;
use zcash_template_provider::calculate_block_commitments_hash;
use zcash_template_provider::types::{BlockTemplate, Hash256};

/// Retarget `template` so the miner share pays `payout_script`.
pub fn apply_solo_payout(
    mut template: BlockTemplate,
    payout_script: &[u8],
) -> Result<BlockTemplate, String> {
    let rewritten = rewrite_miner_payout(&template.coinbase, payout_script)
        .map_err(|e| format!("solo coinbase rewrite failed: {e}"))?;
    if rewritten == template.coinbase {
        return Ok(template);
    }

    template.header.merkle_root = Hash256(merkle_root_for_template(&rewritten, &template)?);
    template.header.hash_block_commitments =
        Hash256(block_commitments_for_template(&rewritten, &template)?);
    template.coinbase = rewritten;
    Ok(template)
}

fn merkle_root_for_template(coinbase: &[u8], template: &BlockTemplate) -> Result<[u8; 32], String> {
    let mut txids = Vec::with_capacity(1 + template.transactions.len());
    txids.push(versioned::txid(coinbase).map_err(|e| format!("solo coinbase txid failed: {e}"))?);
    for (index, tx) in template.transactions.iter().enumerate() {
        let hash = Hash256::from_hex(&tx.hash)
            .map_err(|e| format!("template transaction {index} hash is invalid: {e}"))?;
        txids.push(hash.0);
    }
    Ok(merkle_root_from_txids(&txids))
}

fn block_commitments_for_template(
    coinbase: &[u8],
    template: &BlockTemplate,
) -> Result<[u8; 32], String> {
    let transactions = template
        .transactions
        .iter()
        .enumerate()
        .map(|(index, tx)| {
            hex::decode(&tx.data).map_err(|e| {
                format!("template transaction {index} has invalid data for block commitments: {e}")
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let tx_leaves = versioned::auth_data_leaves(&transactions)
        .map_err(|e| format!("template transaction auth data failed: {e}"))?;
    let auth_data_root = versioned::block_auth_data_root(coinbase, &tx_leaves)
        .map_err(|e| format!("solo coinbase auth data failed: {e}"))?;
    Ok(calculate_block_commitments_hash(&template.chain_history_root, &Hash256(auth_data_root)).0)
}

fn sha256d(data: &[u8]) -> [u8; 32] {
    let first = Sha256::digest(data);
    let second = Sha256::digest(first);
    let mut out = [0u8; 32];
    out.copy_from_slice(&second);
    out
}

/// Zcash transaction merkle root: SHA256d over internal-order txids, duplicating
/// the last leaf when a level has an odd count.
pub fn merkle_root_from_txids(txids: &[[u8; 32]]) -> [u8; 32] {
    if txids.is_empty() {
        return [0u8; 32];
    }

    let mut layer = txids.to_vec();
    while layer.len() > 1 {
        let mut next = Vec::with_capacity(layer.len().div_ceil(2));
        let mut i = 0;
        while i < layer.len() {
            let left = layer[i];
            let right = if i + 1 < layer.len() {
                layer[i + 1]
            } else {
                left
            };
            let mut data = [0u8; 64];
            data[..32].copy_from_slice(&left);
            data[32..].copy_from_slice(&right);
            next.push(sha256d(&data));
            i += 2;
        }
        layer = next;
    }
    layer[0]
}

#[cfg(test)]
mod tests {
    use super::*;
    use zcash_coinbase::address::script_for_transparent_address;
    use zcash_coinbase::tx_parse::parse_transaction;
    use zcash_template_provider::types::{EquihashHeader, TemplateTransaction};

    const V5_COINBASE: &str = "050000800a27a726b4d0d6c20000000041be1900010000000000000000000000000000000000000000000000000000000000000000ffffffff090341be1904f09fa693ffffffff0480b2e60e0000000017a9147e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e87286bee000000000017a914d45cb1adffb5215a42720532a076f02c7c778c908738c94d010000000017a91469a9f95a98fe581b6eb52841ef4806dc4402eb908740787d010000000017a914931fec54c1fea86e574462cc32013f5400b8912987000000";
    const V5_TXID_RPC: &str = "0dd4c87d6aba52431fef01079578826b547a22e444af986368c507918f893e8a";
    const V5_COMMITMENTS_RPC: &str =
        "9fe0f2f50842e3d0d5c4b78554ead8bfaa3314241f6f899d2373b96a3aaecccd";
    const V5_HISTORY_RPC: &str = "94470fa66ebd1a5fdb109a5aa3f3204f14de3a42135e71aa7f4c44055847e0b5";

    fn synthetic_payout_script() -> Vec<u8> {
        // Encoded from prefix t1 and hash 0x11..11. Not a real wallet.
        script_for_transparent_address(&encode_t1([0x11; 20])).unwrap()
    }

    fn encode_t1(hash: [u8; 20]) -> String {
        const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        let mut payload = Vec::from([0x1C, 0xB8]);
        payload.extend_from_slice(&hash);
        let checksum = sha256d(&payload);
        payload.extend_from_slice(&checksum[..4]);

        let mut digits = vec![0u8];
        for &byte in &payload {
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
        let start = digits.iter().position(|&d| d != 0).unwrap_or(digits.len());
        digits[start..]
            .iter()
            .map(|d| ALPHABET[*d as usize] as char)
            .collect()
    }

    fn v5_template() -> BlockTemplate {
        let coinbase = hex::decode(V5_COINBASE).unwrap();
        BlockTemplate {
            template_id: 1,
            height: 1_687_105,
            header: EquihashHeader {
                version: 4,
                prev_hash: Hash256([0; 32]),
                merkle_root: Hash256::from_hex(V5_TXID_RPC).unwrap(),
                hash_block_commitments: Hash256::from_hex(V5_COMMITMENTS_RPC).unwrap(),
                time: 1_654_008_617,
                bits: 0x1f05_5554,
                nonce: [0; 32],
            },
            target: Hash256([0xff; 32]),
            transactions: Vec::<TemplateTransaction>::new(),
            coinbase,
            chain_history_root: Hash256::from_hex(V5_HISTORY_RPC).unwrap(),
            consensus_branch_id: 0xc2d6_d0b4,
            total_fees: 0,
        }
    }

    #[test]
    fn unmodified_v5_coinbase_matches_fixture_commitments() {
        let template = v5_template();
        let coinbase_txid = versioned::txid(&template.coinbase).unwrap();
        assert_eq!(coinbase_txid, template.header.merkle_root.0);
        let recomputed = block_commitments_for_template(&template.coinbase, &template).unwrap();
        assert_eq!(recomputed, template.header.hash_block_commitments.0);
    }

    #[test]
    fn solo_rewrite_updates_payout_merkle_and_commitments() {
        let template = v5_template();
        let original_miner = {
            let parsed = parse_transaction(&template.coinbase).unwrap();
            parsed.outputs[0].script_pubkey.clone()
        };
        let script = synthetic_payout_script();
        let rewritten = apply_solo_payout(template.clone(), &script).unwrap();

        let parsed = parse_transaction(&rewritten.coinbase).unwrap();
        assert_eq!(parsed.outputs[0].script_pubkey, script);
        assert_ne!(parsed.outputs[0].script_pubkey, original_miner);
        for index in 1..parsed.outputs.len() {
            let before = parse_transaction(&template.coinbase).unwrap();
            assert_eq!(parsed.outputs[index].value, before.outputs[index].value);
            assert_eq!(
                parsed.outputs[index].script_pubkey,
                before.outputs[index].script_pubkey
            );
        }

        let expected_root = versioned::txid(&rewritten.coinbase).unwrap();
        assert_eq!(rewritten.header.merkle_root.0, expected_root);
        assert_ne!(rewritten.header.merkle_root, template.header.merkle_root);
        let expected_commitments =
            block_commitments_for_template(&rewritten.coinbase, &rewritten).unwrap();
        assert_eq!(
            rewritten.header.hash_block_commitments.0,
            expected_commitments
        );
        // ZIP 244 authorizing-data commitments cover signatures and proofs, not
        // the transparent outputs. A coinbase-only template can therefore keep
        // the same hashBlockCommitments after a payout-script rewrite, while the
        // merkle root still changes because the txid commits to those outputs.
    }

    #[test]
    fn already_matching_payout_leaves_header_alone() {
        let template = v5_template();
        let parsed = parse_transaction(&template.coinbase).unwrap();
        let script = parsed.outputs[0].script_pubkey.clone();
        let rewritten = apply_solo_payout(template.clone(), &script).unwrap();
        assert_eq!(rewritten.coinbase, template.coinbase);
        assert_eq!(rewritten.header.merkle_root, template.header.merkle_root);
        assert_eq!(
            rewritten.header.hash_block_commitments,
            template.header.hash_block_commitments
        );
    }
}
