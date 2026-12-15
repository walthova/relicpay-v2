use anchor_lang::prelude::*;

use crate::constants::SEED_CREDIT_CONFIG;
use crate::credit::check_unpause_authority;
use crate::errors::RelicPayError;
use crate::events::CreditPauseUpdated;
use crate::state::CreditConfig;

pub fn set_credit_paused_handler(ctx: Context<SetCreditPaused>, paused: bool) -> Result<()> {
    let config = &mut ctx.accounts.credit_config;
    let signer = ctx.accounts.authority.key();
    check_unpause_authority(signer, config.authority, paused)?;
    config.paused = paused;

    emit!(CreditPauseUpdated {
        config: config.key(),
        authority: signer,
        paused,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct SetCreditPaused<'info> {
    #[account(
        mut,
        seeds = [SEED_CREDIT_CONFIG],
        bump = credit_config.bump,
        constraint = (credit_config.authority == authority.key()
            || credit_config.guardian == authority.key()) @ RelicPayError::Unauthorized
    )]
    pub credit_config: Account<'info, CreditConfig>,
    pub authority: Signer<'info>,
}
