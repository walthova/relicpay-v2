use anchor_lang::prelude::*;

use crate::constants::SEED_CREDIT_CONFIG;
use crate::errors::RelicPayError;
use crate::events::CreditGuardianProposed;
use crate::state::CreditConfig;

pub fn propose_credit_guardian_handler(
    ctx: Context<ProposeCreditGuardian>,
    new_guardian: Option<Pubkey>,
) -> Result<()> {
    let config = &mut ctx.accounts.credit_config;
    if let Some(candidate) = new_guardian {
        require!(
            candidate != Pubkey::default() && candidate != config.guardian,
            RelicPayError::InvalidGuardianRotation
        );
    }
    config.pending_guardian = new_guardian;
    emit!(CreditGuardianProposed {
        config: config.key(),
        current_guardian: config.guardian,
        pending_guardian: new_guardian,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct ProposeCreditGuardian<'info> {
    #[account(
        mut,
        seeds = [SEED_CREDIT_CONFIG],
        bump = credit_config.bump,
        has_one = authority @ RelicPayError::Unauthorized
    )]
    pub credit_config: Account<'info, CreditConfig>,
    pub authority: Signer<'info>,
}
