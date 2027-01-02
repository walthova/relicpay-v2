# Security

Relic Pay v2 is **unaudited** and **not deployed**. The v2 credit line, lender shares, collateral strategy, and agent features are built and tested on localnet. Do not send real funds to any deployment of this program.

## Reporting a vulnerability

Please report privately through GitHub's [private vulnerability reporting](https://github.com/walthova/relicpay-v2/security/advisories/new) rather than a public issue. Include the instruction, the accounts involved, and a reproduction (a failing `anchor test` case is ideal).

## Security model

- **Escrow is PDA-owned.** Each agreement's `escrow_usdc` token account is owned by the agreement PDA (`["agreement", buyer, product_id]`). No human key can move it; only program instructions sign for it.
- **Money only moves to recorded parties.** Every instruction that pays a merchant constrains the destination token account to `agreement.merchant` and `agreement.usdc_mint`. Refunds go only to an account owned by the signing buyer.
- **Checked arithmetic.** Overflow returns `MathOverflow`. The reward calculation explicitly treats a vault balance below total staked as zero surplus.
- **Governance singletons are deployer-gated.** `init_protocol_config`, `init_credit_config`, `init_lending_pool`, `init_kamino_config`, and `init_stake_pool` require the program upgrade authority to sign, so nobody can front-run initialization after deploy. `init_stake_pool` also requires a 6-decimal mint. Hand-built clients must pass the new `upgrade_authority` and `program_data` accounts.
- **Kamino CPI targets are allow-listed.** Every Kamino account is checked against the governance-set `KaminoConfig` before any CPI. A mismatch reverts.
- **Emergency controls.** `ProtocolConfig` provides a pause switch, a per-agreement deposit cap and a protocol-wide TVL cap, enforced on every escrow inflow. A credit guardian can set the credit pause to block new draws, but only the credit authority can unpause. Repayments, closing draws, eligible unstaking, and default settlement remain available while paused.
- **Lending-pool safety guards.** `LendingPool` supports a per-draw cap (`max_draw_amount`), a pool utilization cap (`max_utilization_bps`), and a slot cooldown (`min_draw_slot_gap`) that blocks same-slot multi-draw, draw-and-repay, and draw-and-unstake flash-loan bundles when enabled.
- **Two-step signing-key rotation.** `CreditConfig` and `LendingPool` support propose/accept authority rotation with a monotonic `authority_epoch`. Rotation changes authorized keys, not Solana's Ed25519 transaction signature scheme. The credit authority can propose a new pause guardian, who must accept; acceptance increments `guardian_epoch` without changing the pause state. The roles share a key at initialization; see the [devnet readiness checklist](docs/DEVNET_READINESS.md) for the separation gate.

## Known limitations

These are tracked deliberately and must be resolved before mainnet:

| Area | Limitation | Plan |
|---|---|---|
| Stake pool yield | Demo rewards are simulated. A full unstake pays rewards only from the pre-withdrawal surplus: the `pool_vault` balance above `total_staked`. A plain USDC transfer into `pool_vault` funds shared rewards without increasing principal. Unfunded rewards remain accrued; a later `unstake_usdc(0)` can collect them without a new deposit. There is no admin surplus withdrawal. | Build and validate a real stake yield adapter and the yield agent, both in development. No live yield or fixed APY. |
| `create_agreement` mint | `usdc_mint` is caller-chosen. Merchants and checkout integrations must verify `agreement.usdc_mint` before treating an agreement as paid. | Pin the accepted mint(s) in `ProtocolConfig`. |
| Kamino pause preflight | `mock_reserve_looks_paused` reads a byte offset from the **mock** reserve layout. Against the real klend reserve it is a heuristic, not a guarantee. A real mid-CPI failure still reverts the whole transaction. | Read the real klend reserve status field before mainnet. |
| Governance keys | Authorities are single keys on localnet (`CreditConfig` and `LendingPool` support two-step authority rotation with `authority_epoch`). | Move upgrade and governance authority to a multisig (for example Squads) before mainnet and rotate keys via the two-step rotation flow. |
| Demo app | `/api/claude` uses an in-memory, per-instance rate limiter. | Use a shared store (for example Upstash) if the demo gets real traffic. |

## Credit line (localnet)

The agent credit line is built and tested on localnet. It is not deployed and not audited. The lending vault pays the merchant at draw time. Stake principal backs debt and stays in the separate stake vault unless seized or deployed through the [mock collateral strategy](docs/design/COLLATERAL_DEPLOYMENT.md), which is localnet only. See `docs/CREDIT_PRIMITIVE.md` for limitations and state transitions.

- **Lender withdrawals are liquidity-limited.** Funders hold pro-rata pool shares and can withdraw only tracked liquid principal. Active draws can make redemptions temporarily illiquid. Share value counts active principal at face value because draws are overcollateralized in the same mint; principal written off as bad debt is excluded. Direct vault transfers do not mint shares or become withdrawable liquidity.
- **Agent mandates fail closed on merchant scope.** Every mandate must name at least one approved merchant, and every agent purchase must match that allowlist.
- **The merchant allowlist only limits who receives funds.** Allowlisting a merchant that issues prepaid cards, gift cards, or bank payouts effectively lets the agent spend anywhere up to its caps, so owners should treat such merchants as unrestricted spending.
- **Period caps use a rolling window.** `period_cap` and `max_purchases_per_period` apply to every interval of `period_seconds`. A commitment counts until that many seconds have elapsed since it was recorded, so spending the cap at the end of a window cannot reopen a second full cap at the next boundary.
- **USDC depeg (no oracle):** Collateral and debt share the governance-configured mint. Governance can pause new credit draws, but this does not eliminate peg or liquidity risk.
- **Collateral deployed during default:** The mock strategy keeps a liquid floor against active debt. Default freezes the affected line first and settles from the stake vault without an inline redeem CPI. If the vault cannot cover the calculated seizure, settlement fails without a partial transfer and can be retried after recall.
- **Agent key compromise within caps:** Only a mandate the owner has separately authorized with `authorize_agent_credit` can draw up to the minimum of its caps and available credit at approved merchants. Owner custody, tight caps, approval thresholds, and one-tap revoke bound exposure.
- **Unstake vs. pending draw race:** An owner unstaking ahead of an agent draw must be serialized atomically by on-chain checks so neither transaction order can leave an under-collateralized debt.
- **Rounding dust over many small draws:** Credit limits must round down and required collateral must round up in exact base units so repeated small draws cannot bypass LTV limits.
- **Mandate revoked mid-installment plan:** Revoking an agent must block only new draws while keeping existing debt, repayment schedules, unstake guards, and default recovery intact.

## Verifying locally

```bash
cargo test --manifest-path programs/relicpay/Cargo.toml   # unit tests
anchor test                                               # 200 integration tests on localnet
```
