use anchor_lang::prelude::*;

use crate::constants::{BPS_DIVISOR, SEED_LENDING_POOL};
use crate::errors::RelicPayError;
use crate::events::LendingPoolGuardsUpdated;
use crate::state::LendingPool;

pub fn update_lending_pool_guards_handler(
    ctx: Context<UpdateLendingPoolGuards>,
    max_draw_amount: u64,
    max_utilization_bps: u16,
    min_draw_slot_gap: u64,
) -> Result<()> {
    require!(
        u128::from(max_utilization_bps) <= BPS_DIVISOR,
        RelicPayError::InvalidUtilizationCap
    );
    let pool = &mut ctx.accounts.lending_pool;
    pool.max_draw_amount = max_draw_amount;
    pool.max_utilization_bps = max_utilization_bps;
    pool.min_draw_slot_gap = min_draw_slot_gap;

    emit!(LendingPoolGuardsUpdated {
        lending_pool: pool.key(),
        authority: ctx.accounts.authority.key(),
        max_draw_amount,
        max_utilization_bps,
        min_draw_slot_gap,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct UpdateLendingPoolGuards<'info> {
    #[account(
        mut,
        seeds = [SEED_LENDING_POOL],
        bump = lending_pool.bump,
        constraint = lending_pool.authority == authority.key() @ RelicPayError::Unauthorized
    )]
    pub lending_pool: Account<'info, LendingPool>,
    pub authority: Signer<'info>,
}
