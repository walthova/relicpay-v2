//! Withdraw USDC from the stake pool. A full unstake (amount=0 or >= balance)
//! pays simulated rewards only from surplus. After a full unstake, amount=0
//! can collect deferred rewards once the vault has surplus.

use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};

use crate::constants::*;
use crate::credit::max_unstake;
use crate::errors::RelicPayError;
use crate::events::Unstaked;
use crate::math::{calculate_yield, compute_tier, payable_yield};
use crate::state::{CreditConfig, CreditLine, LendingPool, StakePool, UserStake};
use crate::strategy::{check_liquidity, read_strategy};

pub fn handler(ctx: Context<UnstakeUsdc>, amount: u64) -> Result<()> {
    let user_stake = &mut ctx.accounts.user_stake;
    let pool = &mut ctx.accounts.stake_pool;
    let clock = Clock::get()?;

    require!(
        user_stake.owner == ctx.accounts.user.key(),
        RelicPayError::Unauthorized
    );
    let staked_amount = user_stake.staked_amount;
    require!(
        staked_amount > 0 || (amount == 0 && user_stake.yield_accrued > 0),
        RelicPayError::NothingToWithdraw
    );

    let withdraw_principal = if amount == 0 {
        staked_amount
    } else {
        amount.min(staked_amount)
    };
    if ctx.accounts.credit_line.owner == ctx.program_id {
        let data = ctx.accounts.credit_line.try_borrow_data()?;
        let line = CreditLine::try_deserialize(&mut &data[..])?;
        require!(!line.frozen, RelicPayError::CreditLineFrozen);
        if line.min_unstake_slot > 0 {
            require!(
                clock.slot >= line.min_unstake_slot,
                RelicPayError::SameSlotCreditActivity
            );
        }
        if line.outstanding_debt > 0 {
            let data = ctx.accounts.credit_config.try_borrow_data()?;
            let config = CreditConfig::try_deserialize(&mut &data[..])?;
            require!(
                withdraw_principal > 0
                    && withdraw_principal
                        <= max_unstake(staked_amount, config.ltv_bps, line.outstanding_debt)?,
                RelicPayError::CreditCollateralLocked
            );
        }
    }

    let liquid = ctx.accounts.pool_vault.amount;
    let mut protected_principal = pool.total_staked;
    if let Some(strategy) = read_strategy(&ctx.accounts.collateral_strategy)? {
        if strategy.deployed_principal > 0 || strategy.unacknowledged_loss > 0 {
            let data = ctx.accounts.lending_pool.try_borrow_data()?;
            let lending_pool = LendingPool::try_deserialize(&mut &data[..])?;
            check_liquidity(
                liquid,
                withdraw_principal,
                lending_pool.active_principal,
                strategy.min_liquid_buffer,
            )?;
            protected_principal = protected_principal.max(
                lending_pool
                    .active_principal
                    .checked_add(strategy.min_liquid_buffer)
                    .and_then(|floor| floor.checked_add(withdraw_principal))
                    .ok_or(RelicPayError::MathOverflow)?,
            );
        }
    }

    if staked_amount > 0 {
        let elapsed = clock
            .unix_timestamp
            .checked_sub(user_stake.last_update)
            .ok_or(RelicPayError::MathOverflow)?
            .max(0) as u64;
        let new_yield = calculate_yield(staked_amount, pool.yield_rate_bps_annual, elapsed)?;
        user_stake.yield_accrued = user_stake
            .yield_accrued
            .checked_add(new_yield)
            .ok_or(RelicPayError::MathOverflow)?;
    }

    let (yield_paid, yield_deferred) = if withdraw_principal == staked_amount {
        payable_yield(user_stake.yield_accrued, liquid, protected_principal)?
    } else {
        (0, user_stake.yield_accrued)
    };

    let total_out = withdraw_principal
        .checked_add(yield_paid)
        .ok_or(RelicPayError::MathOverflow)?;
    require!(total_out > 0, RelicPayError::NothingToWithdraw);
    check_liquidity(liquid, total_out, 0, 0)?;

    let pool_seeds = &[SEED_STAKE_POOL, &[pool.bump]];
    let signer = &[&pool_seeds[..]];

    token::transfer(
        CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            Transfer {
                from: ctx.accounts.pool_vault.to_account_info(),
                to: ctx.accounts.user_usdc.to_account_info(),
                authority: pool.to_account_info(),
            },
            signer,
        ),
        total_out,
    )?;

    user_stake.staked_amount = user_stake
        .staked_amount
        .checked_sub(withdraw_principal)
        .ok_or(RelicPayError::MathOverflow)?;
    user_stake.yield_accrued = yield_deferred;
    user_stake.last_update = user_stake.last_update.max(clock.unix_timestamp);
    user_stake.tier = compute_tier(user_stake.staked_amount);
    pool.total_staked = pool
        .total_staked
        .checked_sub(withdraw_principal)
        .ok_or(RelicPayError::MathOverflow)?;

    emit!(Unstaked {
        user: user_stake.owner,
        principal: withdraw_principal,
        yield_paid,
        remaining_staked: user_stake.staked_amount,
        tier: user_stake.tier,
        yield_deferred,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct UnstakeUsdc<'info> {
    #[account(mut, seeds = [SEED_STAKE_POOL], bump = stake_pool.bump)]
    pub stake_pool: Account<'info, StakePool>,

    #[account(
        mut,
        seeds = [SEED_USER_STAKE, user.key().as_ref()],
        bump = user_stake.bump,
        constraint = user_stake.owner == user.key() @ RelicPayError::Unauthorized
    )]
    pub user_stake: Account<'info, UserStake>,

    #[account(mut)]
    pub user: Signer<'info>,

    #[account(mut, token::mint = stake_pool.usdc_mint, token::authority = user)]
    pub user_usdc: Account<'info, TokenAccount>,

    #[account(mut, seeds = [SEED_POOL_VAULT, stake_pool.key().as_ref()], bump)]
    pub pool_vault: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,

    /// CHECK: Canonical PDA, deserialized when initialized.
    #[account(seeds = [SEED_CREDIT_LINE, user.key().as_ref()], bump)]
    pub credit_line: UncheckedAccount<'info>,
    /// CHECK: Canonical PDA, required only when the line has debt.
    #[account(seeds = [SEED_CREDIT_CONFIG], bump)]
    pub credit_config: UncheckedAccount<'info>,
    /// CHECK: Canonical strategy PDA; its data is read only after initialization.
    #[account(seeds = [SEED_COLLATERAL_STRATEGY], bump)]
    pub collateral_strategy: UncheckedAccount<'info>,
    /// CHECK: Canonical lending pool PDA; read when the initialized strategy has exposure.
    #[account(seeds = [SEED_LENDING_POOL], bump)]
    pub lending_pool: UncheckedAccount<'info>,
}
