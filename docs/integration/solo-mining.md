# Solo Mining Setup

Solo mode runs the existing pool server as a home pool: the local node builds
the block template, the coinbase pays the operator, and there is no PPS ledger.

This is the mode a single-operator deployment such as a home Umbrel app needs.
It is a configuration of `zcash-pool-server`, not a separate binary. The pool
already fetches templates, validates Equihash shares, submits blocks, and
speaks Stratum V2. Solo mode changes payout and accounting, and adds a small
JSON stats endpoint.

## What solo mode does

- Fetches `getblocktemplate` from the operator's local Zebra or Zakura node.
- Keeps the node's funding-stream outputs and their values.
- Rewrites the miner share (the largest transparent coinbase output) to the
  configured payout address, then recomputes the merkle root and
  `hashBlockCommitments`.
- Accepts shares and submits a found block to the same node.
- Does not persist PPS payout state and does not settle balances.
- Serves `GET /stats` for a dashboard.

Job Declaration is refused in solo mode. The coinbase is owned by the operator
configuration, not by a declaring miner.

## Payout address

Set `solo_mode = true` and `solo_payout_address` to a transparent address:

| Network | P2PKH | P2SH |
|---------|-------|------|
| Mainnet | `t1` | `t3` |
| Testnet | `tm` | `t2` |

Shielded and unified addresses are rejected. The server decodes the address at
startup and refuses to run if the checksum or prefix is wrong.

Example addresses below are synthetic. They are not wallets.

```text
t1KRqwQhktLV4BjbNLiuH6pb3AMoszZKcQB
t3Mg6o2UpMFVtrzqGs7f2VTS6DaiPnFT5rL
```

The node does not need `miner_address` for this rewrite. Solo mode replaces the
miner output on whatever coinbase the node returned, including a dummy script,
and leaves the funding streams as the node encoded them for that height.

## Run it

```bash
SOLO_PAYOUT_ADDRESS=t1KRqwQhktLV4BjbNLiuH6pb3AMoszZKcQB \
  cargo run --release --example run_solo -p zcash-pool-server
```

Environment overrides:

| Variable | Default | Meaning |
|----------|---------|---------|
| `SOLO_PAYOUT_ADDRESS` | required | Transparent payout address |
| `SOLO_ZEBRA_URL` | `http://127.0.0.1:8232` | Node RPC |
| `SOLO_LISTEN` | `0.0.0.0:3333` | Stratum V2 listen address |
| `SOLO_STATS_ADDR` | `127.0.0.1:9100` | JSON stats bind address |
| `SOLO_DIFFICULTY` | `8` | Fixed share difficulty in this pool's unit |

Library configuration uses the same fields on `PoolConfig`:

- `solo_mode`
- `solo_payout_address`
- `stats_addr`
- `vardiff_enabled` (`false` holds `initial_difficulty`)

## Stratum V1 ASICs

Current Equihash ASICs speak Stratum V1. Put `sovright-v1-stratum-proxy` in
front of the solo pool:

```text
ASIC  --SV1-->  V1 proxy  --SV2-->  pool server  --RPC-->  local node
```

The proxy forwards the SV1 username as the worker identity. A username of the
form `address.worker` is accepted; the password is not used for payout. Solo
payout comes from `solo_payout_address`, not from the stratum username.

Zcash V1 firmware is target-based. The proxy sends `mining.set_target` and does
not send Bitcoin-style `mining.set_difficulty`, because some Z15 firmware drops
the session when both arrive.

### Difficulty

s-nomp reports Equihash difficulty on a scale where difficulty 1 equals 8192
network difficulty. This pool's difficulty 1 uses the historical `2^227` share
unit. The conversion for the same share target is:

```text
pool initial_difficulty = s-nomp difficulty / 8
```

s-nomp difficulty 64, the usual ASIC port setting, is pool difficulty **8**.
The solo example uses that value and disables vardiff so the ASIC sees a stable
target. A second, lower-difficulty port can run another pool instance, or the
same instance can leave vardiff enabled for mixed hardware.

## Stats

`GET /stats` returns JSON:

```json
{
  "mode": "solo",
  "template_height": 1687105,
  "connected_workers": 1,
  "blocks_found": 0,
  "workers": [
    {
      "name": "rig1",
      "hashrate_sol_s": 0.0,
      "accepted": 12,
      "rejected": 1,
      "best_share_difficulty": 9.5,
      "blocks_found": 0
    }
  ]
}
```

`template_height` is the height from `getblocktemplate`, the block currently
being assembled. `best_share_difficulty` is the highest difficulty reached by
an accepted share hash, in this pool's difficulty unit. Hashrate is the same
windowed estimate the pool already exports per worker. Bind the stats address
to loopback unless a dashboard on another host must read it.

Prometheus metrics on `metrics_addr` remain available.

## Coinbase and network upgrades

The rewrite changes only the miner output script. Funding-stream scripts and
values stay as the node produced them, so a node that already knows the active
upgrade supplies the right stream set.

Header commitments are recomputed after the rewrite:

- the merkle root uses each transaction's consensus txid (double SHA-256 before
  v5, ZIP 244 / ZIP 248 txids from v5 on);
- `hashBlockCommitments` uses the template `chainhistoryroot` and the auth-data
  root of the rewritten coinbase plus the template transactions.

Limits:

- A coinbase with a Sapling, Orchard, or other shielded bundle is refused. The
  binding signature commits to the transparent outputs.
- A v7 coinbase that pays the miner only with a post-quantum output and no
  legacy transparent output is refused. Transparent `t1`/`t3` payout cannot be
  written into that form.
- NU7 and NU8 funding-stream rules are whatever the local node put in the
  template. Solo mode does not rebuild those outputs from a hardcoded table.

Confirm a rewritten template with the node's `submitblock` proposal mode before
relying on a new network upgrade in production.

## Design choice

Solo mode is a flag on `zcash-pool-server`. A separate binary would duplicate
session handling, share validation, block assembly, and the V1 proxy path. The
PPS pool remains the default. Solo mode turns off the payout ledger, requires
a payout address, rewrites the coinbase, and can expose `/stats`.
