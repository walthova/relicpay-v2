# GPU-metered inference on RelicPay

Localnet only, with throwaway in-memory signers and a six-decimal mock USDC mint. No live deployment or real funds.

## What the PDA can sign

The `AgentMandate` PDA is the upstream channel's **token payer and payer-side authority**, not its voucher signer. In [the pinned Solana Channels program](https://github.com/solana-foundation/payment-channels/tree/ab36e9b4d07b7ccdc49f93986fa774fe9e4c5eba/program/payment_channels/src), `open` and `top_up` check the payer's runtime signer flag. RelicPay supplies it via `invoke_signed`. The upstream `PayerContext` additionally requires the payer's canonical, payer-owned ATA; the owner's delegated USDC account can't be passed directly. RelicPay moves exactly the approved amount from the owner's linked account to the mandate ATA in the same transaction, then opens or tops up the channel from that ATA. A failure rolls both operations back.

The upstream `open` separately requires an **on-curve Ed25519 voucher key** and a rent payer that signs the SOL funding transfer. Here the agent key does both. The agent can pay without the owner's wallet unless the mandate requires a co-sign. The entire ceiling counts against the shared period budget, along with ordinary agent purchases; each open/top-up also consumes one purchase count. Top-ups check the resulting cumulative ceiling against the per-purchase limit and owner-approval threshold. Refunds do not credit that period budget back. The merchant is the sole channel payee.

## Payments and revocation

- **Session:** `POST /infer/session` challenges with `WWW-Authenticate: Payment` and accepts Solana MPP-style cumulative voucher credentials. A registered, open channel must have the expected mint, payee, mandate payer and signer. Each accepted request advances exactly one price increment. In one final transaction the merchant submits the final Ed25519 voucher, distributes the merchant payout, seals, then distributes the owner's refund. This uses the [Solana session voucher wire format](https://github.com/solana-foundation/payment-channels/blob/ab36e9b4d07b7ccdc49f93986fa774fe9e4c5eba/docs/002-http-protocol.md); channel setup/top-up and close use the RelicPay demo client, not a general-purpose MPP control surface or the repo's nonstandard x402 mock.
- **Per call:** `POST /infer/per-call` issues a one-use order. Each order uses the existing two-installment agent agreement path: agent opens and funds the first installment, owner signs the final installment, then the merchant withdraws. The service requires full withdrawal before inference. This measures RelicPay's existing settlement path, not an optimized direct SPL transfer or a claim about x402 exact.
- **Revoke:** New opens and top-ups fail on-chain. The HTTP service checks current confirmed mandate state and generation on each request and stops accepting new vouchers. The Solana Channels program does **not** consult RelicPay; revocation does not invalidate previously accepted vouchers, nor can it cryptographically stop the agent from signing a new voucher on an already funded channel. The remaining exposure is the ceiling until the channel seals. The owner can start the upstream forced-close window and sweep distributed refunds from the mandate ATA even after deleting the revoked mandate. The merchant can cooperatively settle and distribute independently of RelicPay.

This is a single-process demonstration. Request challenges, accepted voucher watermarks, and channel registrations are in memory. Production would need durable watermarks and receipts, merchant-side settlement recovery, an explicit failed-inference/refund policy, and an audit. The demo reserves payment before inference and does not auto-refund model errors. Its fixed 60-second cooperative escape grace is for local testing, not a production recommendation.

**Protocol TVL:** Channel funding requires an initialized `ProtocolConfig`. Open and top-up reserve the deposited amount against the same `tvl_cap` as per-call agreements. A RelicPay PDA records each channel's funded ceiling; the full amount stays reserved even if upstream pays out some or all of the tokens. After upstream marks the channel `Distributed` or deallocates it, anyone can call `release_agent_channel_tvl` to return the recorded ceiling to available headroom. A sealed but undistributed channel does not qualify. Release closes the record and returns its rent to the original rent payer, so the ceiling cannot be released twice. This is independent of mandate revocation or deletion and can be included in the distribution transaction or called later.

## Measured on a Tesla T4

One localnet run, 10 sequential calls per path, alternating paths with the same warmed SmolLM2-135M-Instruct worker (FP16; PyTorch 2.8.0+cu126; driver 580.196.07). A separate local validator was running the repo suite on the same host, so treat timings as illustrative, not a throughput or mainnet benchmark. The model returned “The capital of France is Paris.”

| Metric | Existing per-call settlement | Mandate-funded session |
| --- | ---: | ---: |
| Median paid request, client start to response | 1,629.63 ms | 300.78 ms |
| Median HTTP payment verification | 2.24 ms | 2.71 ms |
| Median model generation | 287.36 ms | 295.57 ms |
| Fee per call, including amortized lifecycle transactions measured | 20,000 lamports | 2,000 lamports |
| Total fee for ten calls, including lifecycle transactions measured | 200,000 lamports | 20,000 lamports |
| Paid to merchant for ten calls | 0.010000 mock USDC | 0.010000 mock USDC |

Per-call latency starts at the order challenge and includes both installments, the due-time wait, and withdrawal, but not post-response close. Session latency starts after open and includes voucher signing, verification and inference, but not batch settlement. The first channel took **385.55 ms / 5,000 lamports** to open, **374.77 ms / 10,000 lamports** to settle, seal and distribute (including the Ed25519 precompile charge), and **422.36 ms / 5,000 lamports** for the owner to recover distributed refunds. Baseline fees were **150,000 lamports** for payment and **50,000** for closing the ten agreements. The table excludes common fixture setup, the second policy-probe channel, and deferred channel-PDA reclaim.

Rent isn't counted as a fee: each baseline agreement and escrow locked **5,254,800 lamports**, returned on close. The first session escrow locked **2,039,280** (returned on distribution); the channel PDA locked **2,672,640** (still held pending the upstream 1,500-slot reclaim gate), and the reusable mandate token account held **2,039,280**. The demo does not reclaim channel-PDA rent or close the reusable token account.

The timing table predates TVL accounting. The current demo includes TVL release in the measured refund transaction and reports the refundable TVL record rent separately.

The shared **0.019000 mock USDC** period cap covered a 0.014000 first channel, a 0.004000 second channel, and a 0.001000 top-up. A third open and another top-up failed. After raising the period cap, the per-channel ceiling still blocked an oversized top-up. Revocation rejected both new funding operations and the next HTTP voucher. A simulation confirmed that the unsealed upstream channel still recognized a freshly signed in-cap voucher after revocation; only the previously accepted voucher was actually settled. Both channels closed, and the owner recovered all 0.009000 mock USDC of headroom even after the mandate account was deleted.

## Reproduce

Build the upstream localnet program from its pinned commit. Build it sequentially with RelicPay: the Solana SBF wrapper can share platform-tool symlinks across builds.

```sh
# In a separate checkout of solana-foundation/payment-channels at ab36e9b4d07b7ccdc49f93986fa774fe9e4c5eba:
cargo build-sbf --tools-version v1.52 --manifest-path program/payment_channels/Cargo.toml
```

From RelicPay's checkout (Node 22+, Anchor 0.32.1, Solana CLI 3.0.11):

```sh
solana-keygen new --silent --no-bip39-passphrase --outfile "$HOME/relic-local-wallet.json"
anchor build --provider.wallet "$HOME/relic-local-wallet.json"

python3 -m venv "$HOME/relic-inference-venv"
"$HOME/relic-inference-venv/bin/pip" install torch==2.8.0 --index-url https://download.pytorch.org/whl/cu126
"$HOME/relic-inference-venv/bin/pip" install transformers==4.56.2
"$HOME/relic-inference-venv/bin/hf" download HuggingFaceTB/SmolLM2-135M-Instruct \
  --revision 12fd25f77366fa6b3b4b768ec3050bf629380bac \
  --local-dir "$HOME/relic-smollm" --include '*.json' model.safetensors

RELIC_PYTHON="$HOME/relic-inference-venv/bin/python" \
RELIC_MODEL="$HOME/relic-smollm" \
RELIC_CHANNEL_SO="/path/to/payment-channels/target/deploy/payment_channels.so" \
TS_NODE_TRANSPILE_ONLY=1 node -r ts-node/register scripts/metered-inference/demo.ts
```

The demo starts its own loopback validator and HTTP service, checks both payment paths and prints a JSON report. It uses CUDA by default and fails rather than silently falling back. For an explicit CPU comparison use `RELIC_DEVICE=cpu`. SmolLM2-135M-Instruct is Apache-2.0; weights are not bundled. The HTTP server takes an injectable inference function; the demo uses a persistent Transformers worker.

Compatibility with Solana CLI 3.0.11's test validator: the client prefunds the channel PDA to the validator's rent minimum in the same transaction as `open`; the pinned upstream build uses Pinocchio's newer rent formula. For an open channel, final settlement distributes the merchant payment and payer refund in separate instructions because the validator's bundled legacy SPL Token program lacks multi-transfer `Batch` CPI support. During forced-close grace, upstream only accepts a final voucher via the merchant-signed `settle_and_seal` instruction. The demo simulates a full-deposit voucher in that state; final distribution with both a merchant payout and a nonzero payer refund requires a Batch-capable SPL Token program.

Suggested Devin Ubuntu blueprint addition (not applied):

```yaml
initialize:
  - uses: github.com/CognitionAI/actions/setup-nvidia-driver@main
```
