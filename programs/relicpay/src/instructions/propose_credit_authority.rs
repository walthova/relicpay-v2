use anchor_lang::prelude::*;

use crate::constants::SEED_CREDIT_CONFIG;
use crate::credit::validate_authority_proposal;
use crate::errors::RelicPayError;
use crate::events::CreditAuthorityProposed;
use crate::state::CreditConfig;

pub fn propose_credit_authority_handler(
    ctx: Context<ProposeCreditAuthority>,
    new_authority: Option<Pubkey>,
) -> Result<()> {
    let config = &mut ctx.accounts.credit_config;
    validate_authority_proposal(config.authority, new_authority)?;
    config.pending_authority = new_authority;

    emit!(CreditAuthorityProposed {
        config: config.key(),
        current_authority: config.authority,
        pending_authority: new_authority,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct ProposeCreditAuthority<'info> {
    #[account(
        mut,
        seeds = [SEED_CREDIT_CONFIG],
        bump = credit_config.bump,
        constraint = credit_config.authority == authority.key() @ RelicPayError::Unauthorized
    )]
    pub credit_config: Account<'info, CreditConfig>,
    pub authority: Signer<'info>,
}
