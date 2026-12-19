use anchor_lang::prelude::*;

#[error_code]
pub enum RelicPayError {
    #[msg("Invalid payment amount — must be greater than zero")]
    InvalidAmount,
    #[msg("Installment count must be between 2 and 12")]
    InvalidInstallments,
    #[msg("Payment interval must be greater than zero")]
    InvalidInterval,
    #[msg("Product ID must be 32 UTF-8 bytes or fewer")]
    InvalidProductId,
    #[msg("Merchant name must be 64 characters or fewer")]
    InvalidMerchantName,
    #[msg("Agreement is not active")]
    AgreementNotActive,
    #[msg("Agreement is not yet complete")]
    AgreementNotComplete,
    #[msg("All installments already paid")]
    AlreadyCompleted,
    #[msg("Next payment is not due yet — check your schedule")]
    PaymentNotDue,
    #[msg("Grace period has not expired — wait 7 days past the missed due date")]
    GracePeriodNotExpired,
    #[msg("Unauthorized — only the authorized wallet can call this")]
    Unauthorized,
    #[msg("Nothing to withdraw")]
    NothingToWithdraw,
    // ── v2 additions (appended so v1 error codes keep their numbers) ──
    #[msg("Arithmetic overflow")]
    MathOverflow,
    #[msg("Merchant has already withdrawn payment for this agreement")]
    AlreadyWithdrawn,
    #[msg("Agreement is still active or has unsettled funds — cannot close")]
    AgreementNotSettled,
    #[msg("Yield rate exceeds the protocol maximum")]
    RateTooHigh,
    // ── v2.1: protocol risk controls ──
    #[msg("Protocol is paused — new deposits are blocked")]
    ProtocolPaused,
    #[msg("Deposit exceeds the per-agreement cap")]
    DepositCapExceeded,
    #[msg("Deposit would exceed the protocol-wide TVL cap")]
    TvlCapExceeded,
    // ── v2.1: Kamino CPI target gating ──
    #[msg("KaminoConfig is disabled — governance has not enabled real Kamino CPI")]
    KaminoConfigDisabled,
    #[msg("Kamino target account does not match the governance-approved KaminoConfig")]
    KaminoAccountMismatch,
    #[msg("Kamino collateral can only be redeemed while an agreement is Active or Completed")]
    AgreementNotRedeemable,
    // ── Agent BNPL: owner-set agent spending mandates ──
    #[msg("Mandate limits are invalid")]
    InvalidMandate,
    #[msg("This agent mandate has been revoked by its owner")]
    MandateRevoked,
    #[msg("This agent mandate has expired")]
    MandateExpired,
    #[msg("Merchant is not on this mandate's approved list")]
    MerchantNotApproved,
    #[msg("Purchase exceeds the mandate's per-purchase cap")]
    AgentPurchaseCapExceeded,
    #[msg("Purchase would exceed the mandate's spending cap for this period")]
    AgentPeriodCapExceeded,
    #[msg("Mandate's purchase count for this period is used up")]
    AgentPurchaseLimitReached,
    #[msg("Purchase is above the owner-approval threshold — the owner must co-sign")]
    OwnerApprovalRequired,
    #[msg("Mandate must be revoked before it can be closed")]
    MandateNotRevoked,
    #[msg("Token account does not match the mandate's bound owner USDC account")]
    MandateTokenAccountMismatch,
    // Agent credit line
    #[msg("LTV exceeds the protocol maximum of 8,000 bps")]
    LtvTooHigh,
    #[msg("Draw exceeds available credit")]
    ExceedsCreditLimit,
    #[msg("Repayment exceeds outstanding debt")]
    RepaymentExceedsDebt,
    // ── v2.1: Kamino collateral settlement guards ──
    #[msg("Agreement has unredeemed Kamino collateral — redeem or use the reconciled instruction")]
    KaminoCollateralPresent,
    #[msg("Kamino reserve is paused — cannot redeem collateral to settle agreement")]
    KaminoReservePaused,
    #[msg("Total price in base units must be at least the installment count")]
    ZeroInstallmentAmount,
    // Agent credit instruction guards
    #[msg("New credit draws are paused")]
    CreditPaused,
    #[msg("This credit line is frozen")]
    CreditLineFrozen,
    #[msg("Withdrawal would leave too little collateral")]
    CreditCollateralLocked,
    #[msg("The lending pool has insufficient available liquidity")]
    InsufficientLendingLiquidity,
    #[msg("The credit draw is not in the required state")]
    InvalidCreditDrawState,
    #[msg("The merchant destination cannot be the lending vault")]
    InvalidCreditDestination,
    #[msg("Credit and collateral must use the configured mint")]
    CreditMintMismatch,
    #[msg("The mandate owner has not authorized credit draws")]
    CreditNotAuthorized,
    #[msg("Credit approval does not match this mandate generation")]
    CreditMandateGenerationMismatch,
    // Lending-pool security guards and authority rotation
    #[msg("Credit activity is blocked within the same slot or cooldown window")]
    SameSlotCreditActivity,
    #[msg("Draw exceeds the lending pool per-draw cap")]
    DrawCapExceeded,
    #[msg("Draw would exceed the lending pool utilization cap")]
    UtilizationCapExceeded,
    #[msg("Utilization cap must be 10,000 bps or less")]
    InvalidUtilizationCap,
    #[msg("Proposed authority cannot be the current authority or default address")]
    InvalidAuthorityRotation,
    #[msg("The credit guardian can pause but cannot unpause credit draws")]
    GuardianCannotUnpause,
    #[msg("Proposed guardian cannot be the current guardian or default address")]
    InvalidGuardianRotation,
    #[msg("Invalid upstream payment channel account")]
    InvalidPaymentChannel,
    #[msg("Upstream payment channel has not distributed its escrow")]
    PaymentChannelNotDistributed,
    #[msg("Deposit is too small to mint one lender share")]
    LenderDepositTooSmall,
    #[msg("Withdrawal exceeds the lender position's shares")]
    InsufficientLenderShares,
    #[msg("Lending-pool share accounting is inconsistent")]
    LendingPoolInsolvent,
    #[msg("The stake vault cannot cover the full transfer or required liquidity floor")]
    CollateralDeployedInsufficientLiquidity,
    #[msg("The deployment cap must be at most 10,000 bps")]
    InvalidCollateralDeploymentCap,
    #[msg("Deployment would exceed the configured share of total stake")]
    CollateralDeploymentCapExceeded,
    #[msg("Collateral deployment is paused")]
    CollateralDeploymentPaused,
    #[msg("The strategy has an unacknowledged principal loss")]
    UnacknowledgedStrategyLoss,
    #[msg("The allocator must be distinct from all authorities and the guardian")]
    InvalidStrategyAllocator,
    #[msg("The strategy must use its approved mock reserve and custody accounts")]
    InvalidCollateralReserve,
    #[msg("Restore stake principal and recall the remaining position before acknowledging loss")]
    StrategyLossNotRestored,
}
