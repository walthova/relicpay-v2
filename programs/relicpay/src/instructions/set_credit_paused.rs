use anchor_lang::prelude::*;

use crate::constants::SEED_CREDIT_CONFIG;
use crate::errors::RelicPayError;
use crate::events::CreditPauseUpdated;
use crate::state::CreditConfig;

pub fn set_credit_paused_handler(ctx: Context<SetCreditPaused>, paused: bool) -> Result<()> {
    let config = &mut ctx.accounts.credit_config;
    config.paused = paused;

    emit!(CreditPauseUpdated {
        config: config.key(),
        authority: ctx.accounts.authority.key(),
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
        constraint = credit_config.authority == authority.key() @ RelicPayError::Unauthorized
    )]
    pub credit_config: Account<'info, CreditConfig>,
    pub authority: Signer<'info>,
}
