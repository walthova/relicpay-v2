# Credit governance: devnet readiness

**Devnet is BLOCKED until the pause guardian and credit authority are different
keys.** A guardian must not hold lending-pool authority either. This checklist
does not authorize deployment. The credit implementation has been exercised
only on localnet and is unaudited.

- [ ] **Non-zero pool guards:** Set non-zero values for `max_draw_amount`,
  `max_utilization_bps`, and `min_draw_slot_gap` in the release configuration
  before any devnet deployment. Initialization leaves all three at zero
  (disabled). Apply and verify those values on the fresh pool before enabling
  credit draws.
- [ ] **Separate governance keys:** Use a multisig for the governance authorities.
  Complete the guardian's two-step handover and verify the guardian differs from
  the credit and lending-pool authorities before enabling credit draws.
- [ ] **Fresh accounts:** #39 changed the layouts of `CreditConfig`,
  `LendingPool`, `CreditLine`, and `CreditDraw`; lender withdrawals extend
  `LendingPool` again and add per-lender `LenderPosition` PDAs. The rolling
  mandate window also changes `AgentMandate`. Plan for fresh accounts, not an
  in-place migration.
- [ ] **SBPFv3 build:** Any devnet build must target SBPFv3 (SIMD-0500 is active
  on devnet).
- [ ] Collateral deployment stays disabled (no CollateralStrategy initialized) on devnet until reviewed.
