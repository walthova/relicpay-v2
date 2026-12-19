use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};

use crate::constants::*;
use crate::credit::{lending_deposit_shares, lending_pool_assets};
use crate::errors::RelicPayError;
use crate::events::LendingPoolFunded;
use crate::state::{LenderPosition, LendingPool};

pub fn fund_lending_pool_handler(ctx: Context<FundLendingPool>, amount: u64) -> Result<()> {
    require!(amount > 0, RelicPayError::InvalidAmount);
    let pool = &mut ctx.accounts.lending_pool;
    let total_assets = lending_pool_assets(pool.total_liquidity, pool.active_principal)?;
    let shares = lending_deposit_shares(amount, total_assets, pool.total_shares)?;

    token::transfer(
        CpiContext::new(
            ctx.accounts.token_program.to_account_info(),
            Transfer {
                from: ctx.accounts.provider_usdc.to_account_info(),
                to: ctx.accounts.lending_vault.to_account_info(),
                authority: ctx.accounts.provider.to_account_info(),
            },
        ),
        amount,
    )?;

    pool.total_liquidity = pool
        .total_liquidity
        .checked_add(amount)
        .ok_or(RelicPayError::MathOverflow)?;
    pool.total_shares = pool
        .total_shares
        .checked_add(shares)
        .ok_or(RelicPayError::MathOverflow)?;

    let position = &mut ctx.accounts.lender_position;
    position.pool = pool.key();
    position.lender = ctx.accounts.provider.key();
    position.bump = ctx.bumps.lender_position;
    position.shares = position
        .shares
        .checked_add(shares)
        .ok_or(RelicPayError::MathOverflow)?;

    emit!(LendingPoolFunded {
        lending_pool: pool.key(),
        lender: ctx.accounts.provider.key(),
        amount,
        shares_minted: shares,
        total_shares: pool.total_shares,
        total_liquidity: pool.total_liquidity,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct FundLendingPool<'info> {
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
    pub provider: Signer<'info>,
    #[account(mut, token::mint = lending_pool.usdc_mint, token::authority = provider)]
    pub provider_usdc: Account<'info, TokenAccount>,
    #[account(
        init_if_needed,
        payer = provider,
        space = 8 + LenderPosition::INIT_SPACE,
        seeds = [SEED_LENDER_POSITION, lending_pool.key().as_ref(), provider.key().as_ref()],
        bump
    )]
    pub lender_position: Account<'info, LenderPosition>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}
