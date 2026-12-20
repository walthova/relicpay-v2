use anchor_lang::prelude::*;
use anchor_lang::solana_program::program_option::COption;
use anchor_spl::token::{Mint, Token, TokenAccount};
use sha2::{Digest, Sha256};

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::{CollateralStrategy, CreditConfig, LendingPool, StakePool};

pub const MOCK_RESERVE_PROGRAM: Pubkey = pubkey!("7EJPUsw32Bkr5T1udjW6sZer4CTFZXSxmoD75RghhEr8");

#[derive(AnchorDeserialize)]
struct MockReserveKeys {
    _authority: Pubkey,
    liquidity_mint: Pubkey,
    collateral_mint: Pubkey,
    liquidity_supply: Pubkey,
}

pub fn check_reserve(
    reserve: &UncheckedAccount,
    usdc_mint: Pubkey,
    collateral_mint: &Account<Mint>,
    liquidity_supply: Pubkey,
) -> Result<()> {
    let data = reserve.try_borrow_data()?;
    let discriminator = Sha256::digest(b"account:Reserve");
    let mut body = data
        .strip_prefix(&discriminator[..8])
        .ok_or(RelicPayError::InvalidCollateralReserve)?;
    let keys = MockReserveKeys::deserialize(&mut body)
        .map_err(|_| error!(RelicPayError::InvalidCollateralReserve))?;
    require!(
        keys.liquidity_mint == usdc_mint
            && keys.collateral_mint == collateral_mint.key()
            && keys.collateral_mint != usdc_mint
            && keys.liquidity_supply == liquidity_supply
            && collateral_mint.mint_authority == COption::Some(reserve.key())
            && collateral_mint.freeze_authority == COption::None,
        RelicPayError::InvalidCollateralReserve
    );
    Ok(())
}

pub fn check_allocator(
    allocator: Pubkey,
    authority: Pubkey,
    credit: &CreditConfig,
    pool: &LendingPool,
) -> Result<()> {
    require!(
        allocator != Pubkey::default()
            && allocator != authority
            && allocator != credit.authority
            && allocator != credit.guardian
            && allocator != pool.authority,
        RelicPayError::InvalidStrategyAllocator
    );
    Ok(())
}

pub fn check_deployment_cap(deployed: u64, total_staked: u64, cap_bps: u16) -> Result<()> {
    require!(
        u128::from(cap_bps) <= BPS_DIVISOR,
        RelicPayError::InvalidCollateralDeploymentCap
    );
    let cap = u128::from(total_staked) * u128::from(cap_bps) / BPS_DIVISOR;
    require!(
        u128::from(deployed) <= cap,
        RelicPayError::CollateralDeploymentCapExceeded
    );
    Ok(())
}

pub fn check_liquidity(vault: u64, outgoing: u64, active: u64, buffer: u64) -> Result<()> {
    let remaining = vault
        .checked_sub(outgoing)
        .ok_or(RelicPayError::CollateralDeployedInsufficientLiquidity)?;
    let floor = active
        .checked_add(buffer)
        .ok_or(RelicPayError::MathOverflow)?;
    require!(
        remaining >= floor,
        RelicPayError::CollateralDeployedInsufficientLiquidity
    );
    Ok(())
}

pub fn read_strategy(account: &UncheckedAccount) -> Result<Option<CollateralStrategy>> {
    if account.owner == &crate::ID {
        Ok(Some(CollateralStrategy::try_deserialize(
            &mut &account.try_borrow_data()?[..],
        )?))
    } else {
        Ok(None)
    }
}

#[derive(Accounts)]
pub struct StrategyPosition<'info> {
    #[account(mut, seeds = [SEED_COLLATERAL_STRATEGY], bump = collateral_strategy.bump)]
    pub collateral_strategy: Box<Account<'info, CollateralStrategy>>,
    #[account(seeds = [SEED_STAKE_POOL], bump = stake_pool.bump)]
    pub stake_pool: Box<Account<'info, StakePool>>,
    #[account(
        mut,
        seeds = [SEED_POOL_VAULT, stake_pool.key().as_ref()],
        bump,
        token::mint = stake_pool.usdc_mint,
        token::authority = stake_pool
    )]
    pub pool_vault: Box<Account<'info, TokenAccount>>,
    #[account(
        mut,
        seeds = [SEED_STRATEGY_COLLATERAL_VAULT, collateral_strategy.key().as_ref()],
        bump,
        token::mint = reserve_collateral_mint,
        token::authority = stake_pool
    )]
    pub strategy_collateral_vault: Box<Account<'info, TokenAccount>>,
    /// CHECK: Bound at strategy initialization; the mock also checks its reserve PDA and custody keys.
    #[account(
        mut,
        address = collateral_strategy.approved_reserve @ RelicPayError::InvalidCollateralReserve,
        owner = MOCK_RESERVE_PROGRAM
    )]
    pub approved_reserve: UncheckedAccount<'info>,
    #[account(mut, token::mint = stake_pool.usdc_mint, token::authority = approved_reserve)]
    pub reserve_liquidity_supply: Box<Account<'info, TokenAccount>>,
    #[account(mut)]
    pub reserve_collateral_mint: Box<Account<'info, Mint>>,
    /// CHECK: Only the executable localnet mock can receive custody authority.
    #[account(address = MOCK_RESERVE_PROGRAM, executable)]
    pub mock_kamino_program: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployment_cap_rounds_down_and_handles_large_stake() {
        assert!(check_deployment_cap(1, 3, 5_000).is_ok());
        assert!(check_deployment_cap(2, 3, 5_000).is_err());
        assert!(check_deployment_cap(u64::MAX, u64::MAX, 10_000).is_ok());
        assert!(check_deployment_cap(0, 0, 10_001).is_err());
    }

    #[test]
    fn liquidity_floor_accepts_exact_boundary_and_rejects_shortfall_or_overflow() {
        assert!(check_liquidity(10, 3, 5, 2).is_ok());
        assert!(check_liquidity(10, 4, 5, 2).is_err());
        assert!(check_liquidity(10, 11, 0, 0).is_err());
        assert!(check_liquidity(u64::MAX, 0, u64::MAX, 1).is_err());
    }
}
