use anchor_lang::prelude::*;

use crate::constants::SEED_AGENT_MANDATE;
use crate::errors::RelicPayError;
use crate::state::AgentMandate;

// The fixed reserve lies outside the variable-length Borsh payload.
// Leave the last byte unused so the previous boolean grant cannot count as a generation.
const GENERATION_OFFSET: usize = AgentMandate::SIZE - 17;
const GRANT_OFFSET: usize = GENERATION_OFFSET + 8;

fn read_generation(data: &[u8], offset: usize) -> Result<u64> {
    let bytes = data
        .get(offset..offset + 8)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(ErrorCode::AccountDidNotDeserialize)?;
    Ok(u64::from_le_bytes(bytes))
}

fn write_generation(data: &mut [u8], offset: usize, generation: u64) -> Result<()> {
    data.get_mut(offset..offset + 8)
        .ok_or(ErrorCode::AccountDidNotSerialize)?
        .copy_from_slice(&generation.to_le_bytes());
    Ok(())
}

pub(super) fn initialize_credit_generation(
    mandate: &AccountInfo<'_>,
    generation: u64,
) -> Result<()> {
    let mut data = mandate.try_borrow_mut_data()?;
    write_generation(&mut data, GENERATION_OFFSET, generation)?;
    write_generation(&mut data, GRANT_OFFSET, 0)
}

pub(super) fn credit_authorized(mandate: &AccountInfo<'_>) -> Result<bool> {
    let data = mandate.try_borrow_data()?;
    let generation = read_generation(&data, GENERATION_OFFSET)?;
    Ok(generation != 0 && read_generation(&data, GRANT_OFFSET)? == generation)
}

pub fn authorize_agent_credit_handler(
    ctx: Context<AuthorizeAgentCredit>,
    expected_generation: u64,
) -> Result<()> {
    let mandate = &ctx.accounts.mandate;
    require!(!mandate.revoked, RelicPayError::MandateRevoked);
    let account = mandate.to_account_info();
    let mut data = account.try_borrow_mut_data()?;
    let generation = read_generation(&data, GENERATION_OFFSET)?;
    require!(
        generation != 0 && generation == expected_generation,
        RelicPayError::CreditMandateGenerationMismatch
    );
    write_generation(&mut data, GRANT_OFFSET, generation)
}

#[derive(Accounts)]
pub struct AuthorizeAgentCredit<'info> {
    pub owner: Signer<'info>,
    #[account(
        mut,
        seeds = [SEED_AGENT_MANDATE, mandate.owner.as_ref(), mandate.agent.as_ref()],
        bump = mandate.bump,
        has_one = owner
    )]
    pub mandate: Account<'info, AgentMandate>,
}
