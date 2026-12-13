use anchor_lang::prelude::*;

use crate::constants::SEED_LENDING_POOL;
use crate::errors::RelicPayError;
use crate::events::LendingPoolAuthorityRotated;
use crate::state::LendingPool;

pub fn accept_lending_pool_authority_handler(
    ctx: Context<AcceptLendingPoolAuthority>,
) -> Result<()> {
    let pool = &mut ctx.accounts.lending_pool;
    let old_authority = pool.authority;
    let new_authority = ctx.accounts.new_authority.key();
    pool.authority = new_authority;
    pool.pending_authority = None;
    pool.authority_epoch = pool
        .authority_epoch
        .checked_add(1)
        .ok_or(RelicPayError::MathOverflow)?;

    emit!(LendingPoolAuthorityRotated {
        lending_pool: pool.key(),
        old_authority,
        new_authority,
        authority_epoch: pool.authority_epoch,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct AcceptLendingPoolAuthority<'info> {
    #[account(
        mut,
        seeds = [SEED_LENDING_POOL],
        bump = lending_pool.bump,
        constraint = lending_pool.pending_authority == Some(new_authority.key())
            @ RelicPayError::Unauthorized
    )]
    pub lending_pool: Account<'info, LendingPool>,
    pub new_authority: Signer<'info>,
}
