use anchor_lang::prelude::*;

use crate::constants::SEED_CREDIT_CONFIG;
use crate::errors::RelicPayError;
use crate::events::CreditGuardianRotated;
use crate::state::CreditConfig;

pub fn accept_credit_guardian_handler(ctx: Context<AcceptCreditGuardian>) -> Result<()> {
    let config = &mut ctx.accounts.credit_config;
    let old_guardian = config.guardian;
    let new_guardian = ctx.accounts.new_guardian.key();
    config.rotate_guardian(new_guardian)?;

    emit!(CreditGuardianRotated {
        config: config.key(),
        old_guardian,
        new_guardian,
        guardian_epoch: config.guardian_epoch,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct AcceptCreditGuardian<'info> {
    #[account(
        mut,
        seeds = [SEED_CREDIT_CONFIG],
        bump = credit_config.bump,
        constraint = credit_config.pending_guardian == Some(new_guardian.key())
            @ RelicPayError::Unauthorized
    )]
    pub credit_config: Account<'info, CreditConfig>,
    pub new_guardian: Signer<'info>,
}
