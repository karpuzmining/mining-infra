//! Solo-mode template rewrite and stats snapshot.
//!
//! These tests use a Zebra getblocktemplate coinbase fixture. They do not need
//! a live node or a solved Equihash share.

use zcash_coinbase::address::script_for_transparent_address;
use zcash_coinbase::tx_parse::parse_transaction;
use zcash_coinbase::versioned;
use zcash_pool_server::{PoolConfig, PoolServer, StatsCollector, apply_solo_payout};
use zcash_template_provider::testutil::MockZebraRpc;
use zcash_template_provider::types::{BlockTemplate, EquihashHeader, Hash256};
use zcash_template_provider::{TemplateProvider, TemplateProviderConfig};

const V5_COINBASE: &str = "050000800a27a726b4d0d6c20000000041be1900010000000000000000000000000000000000000000000000000000000000000000ffffffff090341be1904f09fa693ffffffff0480b2e60e0000000017a9147e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e87286bee000000000017a914d45cb1adffb5215a42720532a076f02c7c778c908738c94d010000000017a91469a9f95a98fe581b6eb52841ef4806dc4402eb908740787d010000000017a914931fec54c1fea86e574462cc32013f5400b8912987000000";

/// Synthetic mainnet P2PKH address for hash160 0x11..11. Not a real wallet.
const SYNTHETIC_T1: &str = "t1KRqwQhktLV4BjbNLiuH6pb3AMoszZKcQB";

fn fixture_template() -> BlockTemplate {
    BlockTemplate {
        template_id: 1,
        height: 1_687_105,
        header: EquihashHeader {
            version: 4,
            prev_hash: Hash256([0; 32]),
            merkle_root: Hash256::from_hex(
                "0dd4c87d6aba52431fef01079578826b547a22e444af986368c507918f893e8a",
            )
            .unwrap(),
            hash_block_commitments: Hash256::from_hex(
                "9fe0f2f50842e3d0d5c4b78554ead8bfaa3314241f6f899d2373b96a3aaecccd",
            )
            .unwrap(),
            time: 1_654_008_617,
            bits: 0x1f05_5554,
            nonce: [0; 32],
        },
        target: Hash256([0xff; 32]),
        transactions: vec![],
        coinbase: hex::decode(V5_COINBASE).unwrap(),
        chain_history_root: Hash256::from_hex(
            "94470fa66ebd1a5fdb109a5aa3f3204f14de3a42135e71aa7f4c44055847e0b5",
        )
        .unwrap(),
        consensus_branch_id: 0xc2d6_d0b4,
        total_fees: 0,
    }
}

#[test]
fn solo_template_pays_operator_and_keeps_funding_streams() {
    let script = script_for_transparent_address(SYNTHETIC_T1).unwrap();
    let template = fixture_template();
    let before = parse_transaction(&template.coinbase).unwrap();

    let rewritten = apply_solo_payout(template, &script).unwrap();
    let after = parse_transaction(&rewritten.coinbase).unwrap();

    assert_eq!(after.outputs[0].script_pubkey, script);
    assert_eq!(after.outputs[0].value, before.outputs[0].value);
    assert_eq!(after.outputs.len(), before.outputs.len());
    for index in 1..before.outputs.len() {
        assert_eq!(after.outputs[index].value, before.outputs[index].value);
        assert_eq!(
            after.outputs[index].script_pubkey,
            before.outputs[index].script_pubkey
        );
    }
    assert_eq!(
        rewritten.header.merkle_root.0,
        versioned::txid(&rewritten.coinbase).unwrap()
    );
}

#[test]
fn solo_pool_server_constructs_with_mock_node() {
    let config = PoolConfig {
        solo_mode: true,
        solo_payout_address: Some(SYNTHETIC_T1.to_string()),
        stats_addr: Some("127.0.0.1:0".parse().unwrap()),
        vardiff_enabled: false,
        initial_difficulty: 8.0,
        payout_state_path: None,
        warn_plain_mode: false,
        metrics_addr: None,
        ..Default::default()
    };
    let provider = TemplateProvider::with_rpc(
        TemplateProviderConfig {
            zebra_url: config.zebra_url.clone(),
            submit_url: None,
            poll_interval_ms: config.template_poll_ms,
        },
        Box::new(MockZebraRpc::new()),
    );
    let server = PoolServer::with_template_provider(config, provider);
    assert!(server.is_ok(), "{:?}", server.err());
}

#[tokio::test]
async fn stats_snapshot_is_json_ready() {
    let stats = StatsCollector::new();
    stats.set_template_height(100).await;
    stats.record_accepted("rig.1", Some(9.5)).await;
    stats.record_rejected("rig.1").await;
    let snap = stats
        .snapshot("solo", 1, &std::collections::HashMap::new())
        .await;
    assert_eq!(snap.mode, "solo");
    assert_eq!(snap.template_height, Some(100));
    assert_eq!(snap.workers[0].accepted, 1);
    assert_eq!(snap.workers[0].rejected, 1);
    assert_eq!(snap.workers[0].best_share_difficulty, 9.5);
}
