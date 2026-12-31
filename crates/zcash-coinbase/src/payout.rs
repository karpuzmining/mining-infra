//! Rewrite a template coinbase so the miner share pays a chosen script.
//!
//! The node builds a consensus-valid coinbase: miner share plus the protocol
//! funding-stream outputs for the next block. Solo mode keeps those outputs and
//! their values, and only replaces the largest transparent output's script.
//! That output is the miner share on Zebra and Zakura templates.

use thiserror::Error;

use crate::tx_parse::{self, ParseError, TxOut};
use crate::versioned;

#[derive(Debug, Error)]
pub enum PayoutRewriteError {
    #[error("parse error: {0}")]
    Parse(#[from] ParseError),
    #[error("coinbase has no transparent outputs")]
    NoOutputs,
    #[error("payout script is empty")]
    EmptyScript,
    #[error("cannot rebuild coinbase: {0}")]
    Rebuild(String),
}

/// Replace the miner payout script, leaving every output value and every
/// funding-stream output unchanged.
///
/// Returns the original bytes when the miner output already pays `payout_script`.
pub fn rewrite_miner_payout(
    coinbase: &[u8],
    payout_script: &[u8],
) -> Result<Vec<u8>, PayoutRewriteError> {
    if payout_script.is_empty() {
        return Err(PayoutRewriteError::EmptyScript);
    }

    let parsed = tx_parse::parse_transaction(coinbase)?;
    if parsed.outputs.is_empty() {
        return Err(PayoutRewriteError::NoOutputs);
    }

    let miner_index = miner_output_index(&parsed.outputs);
    if parsed.outputs[miner_index].script_pubkey == payout_script {
        return Ok(coinbase.to_vec());
    }

    let mut outputs = parsed.outputs.clone();
    outputs[miner_index].script_pubkey = payout_script.to_vec();
    rebuild_with_outputs(coinbase, &parsed, &outputs)
}

/// Index of the miner payout: the largest-value transparent output.
/// Funding-stream outputs are the smaller remainder.
pub fn miner_output_index(outputs: &[TxOut]) -> usize {
    let mut best = 0;
    for (index, output) in outputs.iter().enumerate().skip(1) {
        if output.value > outputs[best].value {
            best = index;
        }
    }
    best
}

fn rebuild_with_outputs(
    coinbase: &[u8],
    parsed: &tx_parse::ParsedTx,
    outputs: &[TxOut],
) -> Result<Vec<u8>, PayoutRewriteError> {
    if versioned::is_versioned_tx(coinbase) {
        return versioned::with_transparent_outputs(coinbase, outputs)
            .map_err(|e| PayoutRewriteError::Rebuild(e.to_string()));
    }
    if parsed.version != 4 {
        return Err(PayoutRewriteError::Rebuild(format!(
            "unsupported coinbase version {}",
            parsed.version
        )));
    }
    Ok(reserialize_v4_with_outputs(parsed, outputs))
}

fn reserialize_v4_with_outputs(parsed: &tx_parse::ParsedTx, outputs: &[TxOut]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(parsed.raw.len() + 32);

    let header = if parsed.is_overwinter_plus {
        parsed.version | (1 << 31)
    } else {
        parsed.version
    };
    buf.extend_from_slice(&header.to_le_bytes());
    if let Some(vgid) = parsed.version_group_id {
        buf.extend_from_slice(&vgid.to_le_bytes());
    }

    tx_parse::push_compact_size(&mut buf, parsed.inputs.len() as u64);
    for input in &parsed.inputs {
        buf.extend_from_slice(&input.prevout_hash);
        buf.extend_from_slice(&input.prevout_index.to_le_bytes());
        tx_parse::push_compact_size(&mut buf, input.script_sig.len() as u64);
        buf.extend_from_slice(&input.script_sig);
        buf.extend_from_slice(&input.sequence.to_le_bytes());
    }

    tx_parse::push_compact_size(&mut buf, outputs.len() as u64);
    for output in outputs {
        buf.extend_from_slice(&output.value.to_le_bytes());
        tx_parse::push_compact_size(&mut buf, output.script_pubkey.len() as u64);
        buf.extend_from_slice(&output.script_pubkey);
    }

    buf.extend_from_slice(&parsed.lock_time.to_le_bytes());
    if let Some(expiry) = parsed.expiry_height {
        buf.extend_from_slice(&expiry.to_le_bytes());
    }
    if let Some(offset) = parsed.trailing_data_offset {
        buf.extend_from_slice(&parsed.raw[offset..]);
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::{encode_transparent_address, script_for_transparent_address};
    use crate::tx_parse::{minimal_v4_coinbase, parse_transaction};

    const V5_TEMPLATE_COINBASE: &str = "050000800a27a726b4d0d6c20000000041be1900010000000000000000000000000000000000000000000000000000000000000000ffffffff090341be1904f09fa693ffffffff0480b2e60e0000000017a9147e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e87286bee000000000017a914d45cb1adffb5215a42720532a076f02c7c778c908738c94d010000000017a91469a9f95a98fe581b6eb52841ef4806dc4402eb908740787d010000000017a914931fec54c1fea86e574462cc32013f5400b8912987000000";
    const V7_TRANSPARENT_COINBASE: &str = "0700008020a387879230e142c1c62d0002000070d0aff6ffffffff0100902f500900000000020000260001902f5009000000001976a914000102030405060708090a0b0c0d0e0f1011121388ac000001000fc1c62d00902f50090000000000000000";
    const V7_PQ_COINBASE: &str = "0700008020a387879230e142c1c62d00020000a0eacdf7ffffffff010060153208000000000200002e00000001601532080000000000017777777777777777777777777777777777777777777777777777777777777777010018c1c62d00902f5009000000000100301a1e0100000000000000";

    fn payout_script() -> Vec<u8> {
        let address = encode_transparent_address([0x1C, 0xB8], [0x11; 20]);
        script_for_transparent_address(&address).unwrap()
    }

    fn assert_only_miner_script_changed(original: &[u8], rewritten: &[u8], script: &[u8]) {
        let before = parse_transaction(original).unwrap();
        let after = parse_transaction(rewritten).unwrap();
        assert_eq!(before.outputs.len(), after.outputs.len());
        let miner = miner_output_index(&before.outputs);
        for (index, (old, new)) in before.outputs.iter().zip(after.outputs.iter()).enumerate() {
            assert_eq!(old.value, new.value, "output {index} value changed");
            if index == miner {
                assert_eq!(new.script_pubkey, script);
            } else {
                assert_eq!(
                    old.script_pubkey, new.script_pubkey,
                    "funding stream output {index} changed"
                );
            }
        }
    }

    #[test]
    fn v4_rewrite_keeps_funding_stream_output() {
        let original = minimal_v4_coinbase();
        let script = payout_script();
        let rewritten = rewrite_miner_payout(&original, &script).unwrap();
        assert_ne!(rewritten, original);
        assert_only_miner_script_changed(&original, &rewritten, &script);
    }

    #[test]
    fn v5_template_rewrite_keeps_funding_streams() {
        let original = hex::decode(V5_TEMPLATE_COINBASE).unwrap();
        let script = payout_script();
        let rewritten = rewrite_miner_payout(&original, &script).unwrap();
        assert_only_miner_script_changed(&original, &rewritten, &script);
        assert_eq!(
            versioned::txid(&rewritten).unwrap(),
            versioned::txid(&rewritten).unwrap()
        );
        assert_ne!(
            versioned::txid(&original).unwrap(),
            versioned::txid(&rewritten).unwrap()
        );
    }

    #[test]
    fn v7_transparent_coinbase_can_be_retargeted() {
        let original = hex::decode(V7_TRANSPARENT_COINBASE).unwrap();
        let script = payout_script();
        let rewritten = rewrite_miner_payout(&original, &script).unwrap();
        assert_only_miner_script_changed(&original, &rewritten, &script);
    }

    #[test]
    fn v7_pq_only_coinbase_is_rejected() {
        let original = hex::decode(V7_PQ_COINBASE).unwrap();
        let err = rewrite_miner_payout(&original, &payout_script()).unwrap_err();
        assert!(
            matches!(err, PayoutRewriteError::NoOutputs),
            "pq-only coinbase should have no legacy miner output, got {err}"
        );
    }

    #[test]
    fn unchanged_when_miner_already_pays_script() {
        let original = hex::decode(V5_TEMPLATE_COINBASE).unwrap();
        let parsed = parse_transaction(&original).unwrap();
        let miner = miner_output_index(&parsed.outputs);
        let script = parsed.outputs[miner].script_pubkey.clone();
        let rewritten = rewrite_miner_payout(&original, &script).unwrap();
        assert_eq!(rewritten, original);
    }
}
