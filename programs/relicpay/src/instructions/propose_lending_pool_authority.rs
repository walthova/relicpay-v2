use anchor_lang::prelude::*;

use crate::constants::SEED_LENDING_POOL;
use crate::credit::validate_authority_proposal;
use crate::errors::RelicPayError;
use crate::events::LendingPoolAuthorityProposed;
use crate::state::LendingPool;

pub fn propose_lending_pool_authority_handler(
    ctx: Context<ProposeLendingPoolAuthority>,
    new_authority: Option<Pubkey>,
) -> Result<()> {
    let pool = &mut ctx.accounts.lending_pool;
    validate_authority_proposal(pool.authority, new_authority)?;
    pool.pending_authority = new_authority;

    emit!(LendingPoolAuthorityProposed {
        lending_pool: pool.key(),
        current_authority: pool.authority,
        pending_authority: new_authority,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct ProposeLendingPoolAuthority<'info> {
    #[account(
        mut,
        seeds = [SEED_LENDING_POOL],
        bump = lending_pool.bump,
        constraint = lending_pool.authority == authority.key() @ RelicPayError::Unauthorized
    )]
    pub lending_pool: Account<'info, LendingPool>,
    pub authority: Signer<'info>,
}
