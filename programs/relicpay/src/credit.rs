//! Pure math for the agent credit line backed by staked USDC.
//!
//! Checked `u128` arithmetic rounds credit limits down and required collateral
//! up. See `docs/CREDIT_PRIMITIVE.md` for the on-chain mechanism.

use anchor_lang::prelude::*;

use crate::constants::{BPS_DIVISOR, MAX_LTV_BPS};
use crate::errors::RelicPayError;

fn require_valid_ltv(ltv_bps: u16) -> Result<()> {
    require!(ltv_bps <= MAX_LTV_BPS, RelicPayError::LtvTooHigh);
    Ok(())
}

/// Maximum credit available against `collateral` at `ltv_bps` (rounded down).
///
/// Rejects any `ltv_bps` above [`MAX_LTV_BPS`] (8,000 bps).
pub fn credit_limit(collateral: u64, ltv_bps: u16) -> Result<u64> {
    require_valid_ltv(ltv_bps)?;

    let limit = (collateral as u128)
        .checked_mul(ltv_bps as u128)
        .ok_or(RelicPayError::MathOverflow)?
        .checked_div(BPS_DIVISOR)
        .ok_or(RelicPayError::MathOverflow)?;

    u64::try_from(limit).map_err(|_| RelicPayError::MathOverflow.into())
}

/// Remaining credit that can be drawn (`credit_limit - debt`, saturating at 0).
pub fn available_credit(collateral: u64, ltv_bps: u16, debt: u64) -> Result<u64> {
    let limit = credit_limit(collateral, ltv_bps)?;
    let available = (limit as u128).saturating_sub(debt as u128);
    u64::try_from(available).map_err(|_| RelicPayError::MathOverflow.into())
}

/// Validates a new draw of `amount` against the credit limit and returns the
/// updated debt.
///
/// Rejects zero-amount draws, invalid LTVs, and any draw that would push debt
/// above `credit_limit(collateral, ltv_bps)`.
pub fn check_draw(amount: u64, collateral: u64, ltv_bps: u16, debt: u64) -> Result<u64> {
    require!(amount > 0, RelicPayError::InvalidAmount);
    let limit = credit_limit(collateral, ltv_bps)?;

    let new_debt = (debt as u128)
        .checked_add(amount as u128)
        .ok_or(RelicPayError::MathOverflow)?;
    require!(new_debt <= limit as u128, RelicPayError::ExceedsCreditLimit);

    u64::try_from(new_debt).map_err(|_| RelicPayError::MathOverflow.into())
}

/// Largest collateral withdrawal that still satisfies
/// `credit_limit(collateral - withdrawn, ltv_bps) >= debt`.
///
/// Rounds required collateral up (`ceil(debt * 10_000 / ltv_bps)`). Returns `0`
/// when `debt > 0` and either `ltv_bps == 0` or the position is already at or
/// above its credit limit.
pub fn max_unstake(collateral: u64, ltv_bps: u16, debt: u64) -> Result<u64> {
    require_valid_ltv(ltv_bps)?;

    if debt == 0 {
        return Ok(collateral);
    }
    if ltv_bps == 0 {
        return Ok(0);
    }

    let ltv = ltv_bps as u128;
    let rounding = ltv.checked_sub(1).ok_or(RelicPayError::MathOverflow)?;
    let numerator = (debt as u128)
        .checked_mul(BPS_DIVISOR)
        .ok_or(RelicPayError::MathOverflow)?
        .checked_add(rounding)
        .ok_or(RelicPayError::MathOverflow)?;
    let required_collateral = numerator
        .checked_div(ltv)
        .ok_or(RelicPayError::MathOverflow)?;

    let withdrawable = (collateral as u128).saturating_sub(required_collateral);
    u64::try_from(withdrawable).map_err(|_| RelicPayError::MathOverflow.into())
}

/// Applies `payment` to `debt` and returns the remaining debt.
///
/// Rejects zero-amount payments and any payment greater than `debt`
/// (overpayment is rejected rather than silently kept).
pub fn apply_repayment(debt: u64, payment: u64) -> Result<u64> {
    require!(payment > 0, RelicPayError::InvalidAmount);
    require!(payment <= debt, RelicPayError::RepaymentExceedsDebt);

    let remaining = (debt as u128)
        .checked_sub(payment as u128)
        .ok_or(RelicPayError::MathOverflow)?;

    u64::try_from(remaining).map_err(|_| RelicPayError::MathOverflow.into())
}

/// Blocks same-slot credit draws and enforces a multi-slot cooldown between
/// draws on the same credit line when `min_draw_slot_gap > 0`.
pub fn check_draw_slot(
    current_slot: u64,
    last_draw_slot: u64,
    min_draw_slot_gap: u64,
) -> Result<()> {
    if min_draw_slot_gap == 0 || last_draw_slot == 0 {
        return Ok(());
    }
    let earliest_slot = last_draw_slot
        .checked_add(min_draw_slot_gap)
        .ok_or(RelicPayError::MathOverflow)?;
    require!(
        current_slot >= earliest_slot,
        RelicPayError::SameSlotCreditActivity
    );
    Ok(())
}

/// Blocks credit actions (repayment or collateral unstake) in the same slot as
/// a recorded draw to prevent single-slot flash-loan round trips.
pub fn check_same_slot_activity(current_slot: u64, recorded_slot: u64) -> Result<()> {
    if recorded_slot > 0 {
        require!(
            current_slot > recorded_slot,
            RelicPayError::SameSlotCreditActivity
        );
    }
    Ok(())
}

/// Enforces lending-pool per-draw cap, available liquidity, and utilization cap
/// using exact `u128` cross-multiplication.
///
/// A cap value of `0` disables that cap.
pub fn check_pool_guards(
    principal: u64,
    total_liquidity: u64,
    active_principal: u64,
    max_draw_amount: u64,
    max_utilization_bps: u16,
) -> Result<()> {
    require!(principal > 0, RelicPayError::InvalidAmount);
    if max_draw_amount > 0 {
        require!(principal <= max_draw_amount, RelicPayError::DrawCapExceeded);
    }
    require!(
        principal <= total_liquidity,
        RelicPayError::InsufficientLendingLiquidity
    );
    if max_utilization_bps > 0 {
        require!(
            u128::from(max_utilization_bps) <= BPS_DIVISOR,
            RelicPayError::InvalidUtilizationCap
        );
        let total_assets = u128::from(total_liquidity)
            .checked_add(u128::from(active_principal))
            .ok_or(RelicPayError::MathOverflow)?;
        let new_active = u128::from(active_principal)
            .checked_add(u128::from(principal))
            .ok_or(RelicPayError::MathOverflow)?;
        let lhs = new_active
            .checked_mul(BPS_DIVISOR)
            .ok_or(RelicPayError::MathOverflow)?;
        let rhs = total_assets
            .checked_mul(u128::from(max_utilization_bps))
            .ok_or(RelicPayError::MathOverflow)?;
        require!(lhs <= rhs, RelicPayError::UtilizationCapExceeded);
    }
    Ok(())
}

/// Tracked lending-pool assets backing lender shares. Bad debt is excluded:
/// it is principal already written off, not an asset lenders can claim.
pub fn lending_pool_assets(total_liquidity: u64, active_principal: u64) -> Result<u64> {
    total_liquidity
        .checked_add(active_principal)
        .ok_or_else(|| error!(RelicPayError::MathOverflow))
}

/// Shares minted for a deposit. The first deposit into an empty pool is 1:1;
/// later deposits round down so they never receive more than pro-rata ownership.
pub fn lending_deposit_shares(amount: u64, total_assets: u64, total_shares: u64) -> Result<u64> {
    require!(amount > 0, RelicPayError::InvalidAmount);
    if total_shares == 0 {
        require!(total_assets == 0, RelicPayError::LendingPoolInsolvent);
        return Ok(amount);
    }
    require!(total_assets > 0, RelicPayError::LendingPoolInsolvent);
    let shares = (amount as u128)
        .checked_mul(total_shares as u128)
        .ok_or(RelicPayError::MathOverflow)?
        .checked_div(total_assets as u128)
        .ok_or(RelicPayError::MathOverflow)?;
    let shares = u64::try_from(shares).map_err(|_| error!(RelicPayError::MathOverflow))?;
    require!(shares > 0, RelicPayError::LenderDepositTooSmall);
    Ok(shares)
}

/// Shares burned for a withdrawal. Withdrawals round up so the pool never
/// pays out more ownership than the shares being burned represent.
pub fn lending_withdrawal_shares(amount: u64, total_assets: u64, total_shares: u64) -> Result<u64> {
    require!(amount > 0, RelicPayError::InvalidAmount);
    require!(total_shares > 0, RelicPayError::InsufficientLenderShares);
    require!(total_assets > 0, RelicPayError::LendingPoolInsolvent);
    let numerator = (amount as u128)
        .checked_mul(total_shares as u128)
        .ok_or(RelicPayError::MathOverflow)?
        .checked_add((total_assets - 1) as u128)
        .ok_or(RelicPayError::MathOverflow)?;
    let shares = numerator
        .checked_div(total_assets as u128)
        .ok_or(RelicPayError::MathOverflow)?;
    u64::try_from(shares).map_err(|_| error!(RelicPayError::MathOverflow))
}

/// Validates a proposed authority rotation target. `None` cancels a pending
/// rotation; `Some(candidate)` must be non-default and differ from the active
/// authority.
pub fn validate_authority_proposal(
    current_authority: Pubkey,
    proposed: Option<Pubkey>,
) -> Result<()> {
    if let Some(candidate) = proposed {
        require!(
            candidate != Pubkey::default() && candidate != current_authority,
            RelicPayError::InvalidAuthorityRotation
        );
    }
    Ok(())
}

pub fn check_unpause_authority(signer: Pubkey, authority: Pubkey, paused: bool) -> Result<()> {
    require!(
        paused || signer == authority,
        RelicPayError::GuardianCannotUnpause
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const USDC: u64 = 1_000_000;

    #[test]
    fn guardian_can_only_pause_and_authority_can_do_both() {
        let authority = Pubkey::new_unique();
        let guardian = Pubkey::new_unique();
        for paused in [false, true] {
            assert!(check_unpause_authority(authority, authority, paused).is_ok());
        }
        assert!(check_unpause_authority(guardian, authority, true).is_ok());
        assert_eq!(
            check_unpause_authority(guardian, authority, false).unwrap_err(),
            error!(RelicPayError::GuardianCannotUnpause)
        );
    }

    #[test]
    fn credit_limit_exact_80_percent_boundary() {
        assert_eq!(credit_limit(500 * USDC, 8_000).unwrap(), 400 * USDC);
        assert_eq!(credit_limit(10_000, 8_000).unwrap(), 8_000);
        // Floors down on non-exact divisions: 1 * 8_000 / 10_000 = 0, 2 * 8_000 / 10_000 = 1.
        assert_eq!(credit_limit(1, 8_000).unwrap(), 0);
        assert_eq!(credit_limit(2, 8_000).unwrap(), 1);
        assert_eq!(credit_limit(9_999, 8_000).unwrap(), 7_999);
    }

    #[test]
    fn draw_exact_available_succeeds_and_one_more_base_unit_fails() {
        let collateral = 500 * USDC;
        let debt = 180 * USDC;
        let avail = available_credit(collateral, 8_000, debt).unwrap();
        assert_eq!(avail, 220 * USDC);

        let full_debt = check_draw(avail, collateral, 8_000, debt).unwrap();
        assert_eq!(full_debt, 400 * USDC);
        assert_eq!(available_credit(collateral, 8_000, full_debt).unwrap(), 0);

        assert_eq!(
            check_draw(avail + 1, collateral, 8_000, debt).unwrap_err(),
            error!(RelicPayError::ExceedsCreditLimit)
        );
        assert_eq!(
            check_draw(1, collateral, 8_000, full_debt).unwrap_err(),
            error!(RelicPayError::ExceedsCreditLimit)
        );
        assert_eq!(
            check_draw(0, collateral, 8_000, debt).unwrap_err(),
            error!(RelicPayError::InvalidAmount)
        );
    }

    #[test]
    fn zero_collateral_has_zero_credit_and_blocks_draws() {
        assert_eq!(credit_limit(0, 8_000).unwrap(), 0);
        assert_eq!(available_credit(0, 8_000, 0).unwrap(), 0);
        assert_eq!(max_unstake(0, 8_000, 0).unwrap(), 0);
        assert_eq!(
            check_draw(1, 0, 8_000, 0).unwrap_err(),
            error!(RelicPayError::ExceedsCreditLimit)
        );
    }

    #[test]
    fn ltv_zero_blocks_draws_and_handles_unstake() {
        let collateral = 500 * USDC;
        assert_eq!(credit_limit(collateral, 0).unwrap(), 0);
        assert_eq!(available_credit(collateral, 0, 0).unwrap(), 0);
        assert_eq!(available_credit(collateral, 0, 10 * USDC).unwrap(), 0);
        assert_eq!(
            check_draw(1, collateral, 0, 0).unwrap_err(),
            error!(RelicPayError::ExceedsCreditLimit)
        );
        // With no debt, all collateral is withdrawable even at 0 LTV.
        assert_eq!(max_unstake(collateral, 0, 0).unwrap(), collateral);
        // With any debt at 0 LTV, no collateral can be withdrawn.
        assert_eq!(max_unstake(collateral, 0, 1).unwrap(), 0);
    }

    #[test]
    fn ltv_above_8000_rejected() {
        assert_eq!(
            credit_limit(500 * USDC, 8_001).unwrap_err(),
            error!(RelicPayError::LtvTooHigh)
        );
        assert_eq!(
            available_credit(500 * USDC, 8_001, 0).unwrap_err(),
            error!(RelicPayError::LtvTooHigh)
        );
        assert_eq!(
            check_draw(1, 500 * USDC, 8_001, 0).unwrap_err(),
            error!(RelicPayError::LtvTooHigh)
        );
        assert_eq!(
            max_unstake(500 * USDC, 8_001, 0).unwrap_err(),
            error!(RelicPayError::LtvTooHigh)
        );
        assert_eq!(
            credit_limit(500 * USDC, u16::MAX).unwrap_err(),
            error!(RelicPayError::LtvTooHigh)
        );
    }

    #[test]
    fn u64_max_collateral_does_not_overflow() {
        let expected_limit = ((u64::MAX as u128) * 8_000 / 10_000) as u64;
        assert_eq!(credit_limit(u64::MAX, 8_000).unwrap(), expected_limit);
        assert_eq!(
            available_credit(u64::MAX, 8_000, expected_limit).unwrap(),
            0
        );
        assert_eq!(
            check_draw(expected_limit, u64::MAX, 8_000, 0).unwrap(),
            expected_limit
        );
        // Drawing 1 more base unit past u64::MAX's credit limit fails cleanly.
        assert_eq!(
            check_draw(1, u64::MAX, 8_000, expected_limit).unwrap_err(),
            error!(RelicPayError::ExceedsCreditLimit)
        );
        // u64::MAX debt + u64::MAX draw does not panic or wrap.
        assert_eq!(
            check_draw(u64::MAX, u64::MAX, 8_000, u64::MAX).unwrap_err(),
            error!(RelicPayError::ExceedsCreditLimit)
        );
        // max_unstake at u64::MAX collateral and max debt leaves required collateral without overflow.
        let unstake = max_unstake(u64::MAX, 8_000, expected_limit).unwrap();
        let remaining = u64::MAX - unstake;
        assert!(credit_limit(remaining, 8_000).unwrap() >= expected_limit);
        assert!(credit_limit(remaining - 1, 8_000).unwrap() < expected_limit);
        // Under-collateralized at u64::MAX debt returns 0 cleanly without overflow.
        assert_eq!(max_unstake(u64::MAX, 1, u64::MAX).unwrap(), 0);
    }

    #[test]
    fn repay_restores_availability_and_rejects_overpayment() {
        let collateral = 500 * USDC;
        let debt = check_draw(180 * USDC, collateral, 8_000, 0).unwrap();
        assert_eq!(
            available_credit(collateral, 8_000, debt).unwrap(),
            220 * USDC
        );

        let after_partial = apply_repayment(debt, 60 * USDC).unwrap();
        assert_eq!(after_partial, 120 * USDC);
        assert_eq!(
            available_credit(collateral, 8_000, after_partial).unwrap(),
            280 * USDC
        );

        // Overpayment by 1 base unit is rejected.
        assert_eq!(
            apply_repayment(after_partial, after_partial + 1).unwrap_err(),
            error!(RelicPayError::RepaymentExceedsDebt)
        );
        // Zero payment is rejected.
        assert_eq!(
            apply_repayment(after_partial, 0).unwrap_err(),
            error!(RelicPayError::InvalidAmount)
        );

        let cleared = apply_repayment(after_partial, after_partial).unwrap();
        assert_eq!(cleared, 0);
        assert_eq!(
            available_credit(collateral, 8_000, cleared).unwrap(),
            400 * USDC
        );

        // Paying against zero debt is rejected as overpayment.
        assert_eq!(
            apply_repayment(0, 1).unwrap_err(),
            error!(RelicPayError::RepaymentExceedsDebt)
        );
    }

    #[test]
    fn max_unstake_leaves_exact_required_collateral() {
        // Exact division: 180 USDC debt at 80% LTV requires 225 USDC collateral, leaving 275 USDC withdrawable.
        let collateral = 500 * USDC;
        let debt = 180 * USDC;
        let withdrawable = max_unstake(collateral, 8_000, debt).unwrap();
        assert_eq!(withdrawable, 275 * USDC);
        let remaining = collateral - withdrawable;
        assert_eq!(credit_limit(remaining, 8_000).unwrap(), debt);
        assert!(credit_limit(remaining - 1, 8_000).unwrap() < debt);

        // Non-exact division: 1 base unit of debt at 80% LTV requires ceil(10_000 / 8_000) = 2 base units.
        let small_withdrawable = max_unstake(10, 8_000, 1).unwrap();
        assert_eq!(small_withdrawable, 8);
        assert!(credit_limit(10 - small_withdrawable, 8_000).unwrap() >= 1);
        assert!(credit_limit(10 - small_withdrawable - 1, 8_000).unwrap() < 1);

        // Odd LTV (7,501 bps) and odd debt (333 base units): verify tight boundary invariant.
        let odd_withdrawable = max_unstake(1_000, 7_501, 333).unwrap();
        let odd_remaining = 1_000 - odd_withdrawable;
        assert!(credit_limit(odd_remaining, 7_501).unwrap() >= 333);
        assert!(credit_limit(odd_remaining - 1, 7_501).unwrap() < 333);

        // Already under-collateralized (e.g. after LTV reduction): nothing can be unstaked.
        assert_eq!(max_unstake(500 * USDC, 5_000, 300 * USDC).unwrap(), 0);
        assert_eq!(available_credit(500 * USDC, 5_000, 300 * USDC).unwrap(), 0);
    }

    #[test]
    fn credit_demo_numbers_match_app() {
        // Mirrors app/src/lib/creditDemo.ts in 6-decimal USDC base units:
        // COLLATERAL = 500, CREDIT_LIMIT = 400 (80% LTV), PURCHASE_PRICE = 180,
        // three equal repayments of 60.
        let collateral = 500 * USDC;
        let ltv_bps = 8_000;
        let draw = 180 * USDC;
        let payment = 60 * USDC;

        // Open credit line: 500 USDC collateral -> 400 USDC limit, 400 available.
        assert_eq!(credit_limit(collateral, ltv_bps).unwrap(), 400 * USDC);
        assert_eq!(
            available_credit(collateral, ltv_bps, 0).unwrap(),
            400 * USDC
        );

        // Agent draws 180 USDC -> 180 debt, 220 available.
        let debt = check_draw(draw, collateral, ltv_bps, 0).unwrap();
        assert_eq!(debt, 180 * USDC);
        assert_eq!(
            available_credit(collateral, ltv_bps, debt).unwrap(),
            220 * USDC
        );

        // Installment 1 (day 30): repay 60 -> 120 debt, 280 available.
        let debt = apply_repayment(debt, payment).unwrap();
        assert_eq!(debt, 120 * USDC);
        assert_eq!(
            available_credit(collateral, ltv_bps, debt).unwrap(),
            280 * USDC
        );

        // Installment 2 (day 60): repay 60 -> 60 debt, 340 available.
        let debt = apply_repayment(debt, payment).unwrap();
        assert_eq!(debt, 60 * USDC);
        assert_eq!(
            available_credit(collateral, ltv_bps, debt).unwrap(),
            340 * USDC
        );

        // Installment 3 (day 90): repay 60 -> 0 debt, 400 available.
        let debt = apply_repayment(debt, payment).unwrap();
        assert_eq!(debt, 0);
        assert_eq!(
            available_credit(collateral, ltv_bps, debt).unwrap(),
            400 * USDC
        );
        assert_eq!(max_unstake(collateral, ltv_bps, debt).unwrap(), collateral);
    }

    #[test]
    fn draw_slot_blocks_same_slot_and_enforces_cooldown() {
        // First draw on a fresh credit line or disabled guard (gap 0) is allowed.
        assert!(check_draw_slot(100, 0, 0).is_ok());
        assert!(check_draw_slot(100, 0, 10).is_ok());
        assert!(check_draw_slot(100, 100, 0).is_ok());

        // Gap 1 blocks same-slot draws and allows the next slot.
        assert_eq!(
            check_draw_slot(100, 100, 1).unwrap_err(),
            error!(RelicPayError::SameSlotCreditActivity)
        );
        assert!(check_draw_slot(101, 100, 1).is_ok());

        // Multi-slot cooldown blocks slots before last_draw_slot + gap.
        assert_eq!(
            check_draw_slot(104, 100, 5).unwrap_err(),
            error!(RelicPayError::SameSlotCreditActivity)
        );
        assert!(check_draw_slot(105, 100, 5).is_ok());

        // Overflowing gap fails with MathOverflow instead of wrapping.
        assert_eq!(
            check_draw_slot(u64::MAX, u64::MAX, 1).unwrap_err(),
            error!(RelicPayError::MathOverflow)
        );

        // Same-slot activity helper allows unrecorded slot 0 and later slots, blocks same slot.
        assert!(check_same_slot_activity(100, 0).is_ok());
        assert_eq!(
            check_same_slot_activity(100, 100).unwrap_err(),
            error!(RelicPayError::SameSlotCreditActivity)
        );
        assert!(check_same_slot_activity(101, 100).is_ok());
    }

    #[test]
    fn pool_guards_enforce_draw_cap_and_utilization_boundaries() {
        let pool_liq = 1_000 * USDC;

        // Disabled caps (0) allow drawing up to full liquidity.
        assert!(check_pool_guards(pool_liq, pool_liq, 0, 0, 0).is_ok());
        assert_eq!(
            check_pool_guards(pool_liq + 1, pool_liq, 0, 0, 0).unwrap_err(),
            error!(RelicPayError::InsufficientLendingLiquidity)
        );
        assert_eq!(
            check_pool_guards(0, pool_liq, 0, 0, 0).unwrap_err(),
            error!(RelicPayError::InvalidAmount)
        );

        // Per-draw cap allows exact cap and rejects 1 base unit over.
        assert!(check_pool_guards(250 * USDC, pool_liq, 0, 250 * USDC, 0).is_ok());
        assert_eq!(
            check_pool_guards(250 * USDC + 1, pool_liq, 0, 250 * USDC, 0).unwrap_err(),
            error!(RelicPayError::DrawCapExceeded)
        );

        // Utilization cap at 80% (8,000 bps) on 1,000 USDC total assets.
        assert!(check_pool_guards(800 * USDC, pool_liq, 0, 0, 8_000).is_ok());
        assert_eq!(
            check_pool_guards(800 * USDC + 1, pool_liq, 0, 0, 8_000).unwrap_err(),
            error!(RelicPayError::UtilizationCapExceeded)
        );

        // With 600 USDC active and 400 USDC liquid (1,000 total assets), 200 more hits exact 80%.
        assert!(check_pool_guards(200 * USDC, 400 * USDC, 600 * USDC, 0, 8_000).is_ok());
        assert_eq!(
            check_pool_guards(200 * USDC + 1, 400 * USDC, 600 * USDC, 0, 8_000).unwrap_err(),
            error!(RelicPayError::UtilizationCapExceeded)
        );

        // Invalid utilization cap above 10,000 bps is rejected.
        assert_eq!(
            check_pool_guards(1, pool_liq, 0, 0, 10_001).unwrap_err(),
            error!(RelicPayError::InvalidUtilizationCap)
        );

        // Large u64::MAX values do not overflow u128 cross-multiplication.
        assert!(check_pool_guards(1, u64::MAX, u64::MAX, 0, 10_000).is_ok());
    }

    #[test]
    fn authority_proposal_rejects_default_and_self_and_allows_cancel() {
        let current = Pubkey::new_from_array([1u8; 32]);
        let next = Pubkey::new_from_array([2u8; 32]);

        assert!(validate_authority_proposal(current, Some(next)).is_ok());
        assert!(validate_authority_proposal(current, None).is_ok());
        assert_eq!(
            validate_authority_proposal(current, Some(current)).unwrap_err(),
            error!(RelicPayError::InvalidAuthorityRotation)
        );
        assert_eq!(
            validate_authority_proposal(current, Some(Pubkey::default())).unwrap_err(),
            error!(RelicPayError::InvalidAuthorityRotation)
        );
    }

    #[test]
    fn lender_share_math_is_pro_rata_and_rounds_against_the_caller() {
        assert_eq!(
            lending_pool_assets(400 * USDC, 600 * USDC).unwrap(),
            1_000 * USDC
        );

        // The first deposit into an empty pool is 1:1.
        assert_eq!(
            lending_deposit_shares(250 * USDC, 0, 0).unwrap(),
            250 * USDC
        );
        // Later deposits round down: 100 * 1_000 / 2_000 = 50.
        assert_eq!(
            lending_deposit_shares(100 * USDC, 2_000 * USDC, 1_000 * USDC).unwrap(),
            50 * USDC
        );
        // A positive deposit that cannot mint even one share is rejected.
        assert_eq!(
            lending_deposit_shares(1, 1_000, 1).unwrap_err(),
            error!(RelicPayError::LenderDepositTooSmall)
        );

        // Withdrawals round up: 333 * 3 / 1_000 burns 1 share, while 334 burns 2.
        assert_eq!(lending_withdrawal_shares(333, 1_000, 3).unwrap(), 1);
        assert_eq!(lending_withdrawal_shares(334, 1_000, 3).unwrap(), 2);
        // Withdrawing exact full asset value burns every share.
        assert_eq!(lending_withdrawal_shares(1_000, 1_000, 3).unwrap(), 3);
    }

    #[test]
    fn lender_share_math_rejects_inconsistent_or_overflowing_state() {
        assert_eq!(
            lending_deposit_shares(1, 100, 0).unwrap_err(),
            error!(RelicPayError::LendingPoolInsolvent)
        );
        assert_eq!(
            lending_deposit_shares(1, 0, 1).unwrap_err(),
            error!(RelicPayError::LendingPoolInsolvent)
        );
        assert_eq!(
            lending_withdrawal_shares(1, 100, 0).unwrap_err(),
            error!(RelicPayError::InsufficientLenderShares)
        );
        assert_eq!(
            lending_withdrawal_shares(1, 0, 1).unwrap_err(),
            error!(RelicPayError::LendingPoolInsolvent)
        );
        assert_eq!(
            lending_deposit_shares(0, 0, 0).unwrap_err(),
            error!(RelicPayError::InvalidAmount)
        );
        assert_eq!(
            lending_withdrawal_shares(0, 100, 100).unwrap_err(),
            error!(RelicPayError::InvalidAmount)
        );
        assert!(lending_pool_assets(u64::MAX, 1).is_err());
        assert_eq!(
            lending_deposit_shares(u64::MAX, u64::MAX, u64::MAX).unwrap(),
            u64::MAX
        );
        assert_eq!(
            lending_withdrawal_shares(u64::MAX, u64::MAX, u64::MAX).unwrap(),
            u64::MAX
        );
    }
}
