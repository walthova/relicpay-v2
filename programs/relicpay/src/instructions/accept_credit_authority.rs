use anchor_lang::prelude::*;

use crate::constants::SEED_CREDIT_CONFIG;
use crate::errors::RelicPayError;
use crate::events::{CreditAuthorityRotated, CreditGuardianProposed, CreditGuardianRotated};
use crate::state::CreditConfig;

pub fn accept_credit_authority_handler(ctx: Context<AcceptCreditAuthority>) -> Result<()> {
    let config = &mut ctx.accounts.credit_config;
    let old_authority = config.authority;
    let new_authority = ctx.accounts.new_authority.key();
    config.authority = new_authority;
    config.pending_authority = None;
    config.authority_epoch = config
        .authority_epoch
        .checked_add(1)
        .ok_or(RelicPayError::MathOverflow)?;

    if config.pending_guardian.take().is_some() {
        emit!(CreditGuardianProposed {
            config: config.key(),
            current_guardian: config.guardian,
            pending_guardian: None,
        });
    }
    if config.guardian == old_authority {
        config.rotate_guardian(new_authority)?;
        emit!(CreditGuardianRotated {
            config: config.key(),
            old_guardian: old_authority,
            new_guardian: new_authority,
            guardian_epoch: config.guardian_epoch,
        });
    }

    emit!(CreditAuthorityRotated {
        config: config.key(),
        old_authority,
        new_authority,
        authority_epoch: config.authority_epoch,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct AcceptCreditAuthority<'info> {
    #[account(
        mut,
        seeds = [SEED_CREDIT_CONFIG],
        bump = credit_config.bump,
        constraint = credit_config.pending_authority == Some(new_authority.key())
            @ RelicPayError::Unauthorized
    )]
    pub credit_config: Account<'info, CreditConfig>,
    pub new_authority: Signer<'info>,
}
