use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};

use crate::constants::*;
use crate::credit::{lending_pool_assets, lending_withdrawal_shares};
use crate::errors::RelicPayError;
use crate::events::LendingPoolWithdrawn;
use crate::state::{LenderPosition, LendingPool};

pub fn withdraw_lending_pool_handler(ctx: Context<WithdrawLendingPool>, amount: u64) -> Result<()> {
    let pool = &mut ctx.accounts.lending_pool;
    let position = &mut ctx.accounts.lender_position;
    require!(
        amount <= pool.total_liquidity,
        RelicPayError::InsufficientLendingLiquidity
    );
    let total_assets = lending_pool_assets(pool.total_liquidity, pool.active_principal)?;
    let shares = lending_withdrawal_shares(amount, total_assets, pool.total_shares)?;
    require!(
        shares <= position.shares,
        RelicPayError::InsufficientLenderShares
    );

    position.shares = position
        .shares
        .checked_sub(shares)
        .ok_or(RelicPayError::MathOverflow)?;
    pool.total_shares = pool
        .total_shares
        .checked_sub(shares)
        .ok_or(RelicPayError::MathOverflow)?;
    pool.total_liquidity = pool
        .total_liquidity
        .checked_sub(amount)
        .ok_or(RelicPayError::MathOverflow)?;
    pool.total_withdrawn = pool
        .total_withdrawn
        .checked_add(amount)
        .ok_or(RelicPayError::MathOverflow)?;

    if position.shares == 0 {
        position.close(ctx.accounts.lender.to_account_info())?;
    }

    token::transfer(
        CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            Transfer {
                from: ctx.accounts.lending_vault.to_account_info(),
                to: ctx.accounts.lender_usdc.to_account_info(),
                authority: pool.to_account_info(),
            },
            &[&[SEED_LENDING_POOL, &[pool.bump]]],
        ),
        amount,
    )?;

    emit!(LendingPoolWithdrawn {
        lending_pool: pool.key(),
        lender: ctx.accounts.lender.key(),
        amount,
        shares_burned: shares,
        total_shares: pool.total_shares,
        total_liquidity: pool.total_liquidity,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct WithdrawLendingPool<'info> {
    #[account(mut, seeds = [SEED_LENDING_POOL], bump = lending_pool.bump)]
    pub lending_pool: Account<'info, LendingPool>,
    #[account(
        mut,
        seeds = [SEED_LENDING_VAULT, lending_pool.key().as_ref()],
        bump,
        token::mint = lending_pool.usdc_mint,
        token::authority = lending_pool
    )]
    pub lending_vault: Account<'info, TokenAccount>,
    #[account(mut)]
    pub lender: Signer<'info>,
    #[account(mut, token::mint = lending_pool.usdc_mint, token::authority = lender)]
    pub lender_usdc: Account<'info, TokenAccount>,
    #[account(
        mut,
        seeds = [SEED_LENDER_POSITION, lending_pool.key().as_ref(), lender.key().as_ref()],
        bump = lender_position.bump,
        constraint = lender_position.pool == lending_pool.key() @ RelicPayError::Unauthorized,
        constraint = lender_position.lender == lender.key() @ RelicPayError::Unauthorized
    )]
    pub lender_position: Account<'info, LenderPosition>,
    pub token_program: Program<'info, Token>,
}
