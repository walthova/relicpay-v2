use anchor_lang::prelude::*;
use anchor_lang::solana_program::{
    instruction::{AccountMeta, Instruction},
    program::invoke_signed,
};
use anchor_spl::{
    associated_token::AssociatedToken,
    token::{self, Mint, Token, TokenAccount, Transfer},
};

use super::{
    agent_mandate::record_purchase,
    protocol_config::{apply_tvl_decrease, apply_tvl_increase, check_not_paused},
};
use crate::{constants::*, errors::RelicPayError, state::AgentMandate};

const CHANNEL_PROGRAM: Pubkey = pubkey!("CHNLxYvVA28MJP9PrFuDXccuoGXAx7jBacfLEkahyGsX");
const GRACE_SECONDS: u32 = 60;
const SEED_CHANNEL_TVL: &[u8] = b"channel_tvl";

#[account]
#[derive(InitSpace)]
pub struct AgentChannelTvl {
    pub deposited: u64,
    pub rent_payer: Pubkey,
}

fn channel_cpi<'info>(
    program: AccountInfo<'info>,
    payer: AccountInfo<'info>,
    owner: Pubkey,
    agent: Pubkey,
    bump: u8,
    data: Vec<u8>,
    accounts: Vec<(AccountInfo<'info>, bool)>,
    payer_writable: bool,
) -> Result<()> {
    let mut keys = Vec::with_capacity(accounts.len() + 1);
    let mut infos = Vec::with_capacity(accounts.len() + 2);
    keys.push(AccountMeta {
        pubkey: payer.key(),
        is_signer: true,
        is_writable: payer_writable,
    });
    infos.push(payer);
    for (info, writable) in accounts {
        keys.push(AccountMeta {
            pubkey: info.key(),
            is_signer: info.is_signer,
            is_writable: writable,
        });
        infos.push(info);
    }
    infos.push(program);
    let seeds: &[&[u8]] = &[SEED_AGENT_MANDATE, owner.as_ref(), agent.as_ref(), &[bump]];
    invoke_signed(
        &Instruction {
            program_id: CHANNEL_PROGRAM,
            accounts: keys,
            data,
        },
        &infos,
        &[seeds],
    )?;
    Ok(())
}

fn fund<'info>(
    mandate: &Account<'info, AgentMandate>,
    source: AccountInfo<'info>,
    vault: AccountInfo<'info>,
    token_program: AccountInfo<'info>,
    amount: u64,
) -> Result<()> {
    let seeds: &[&[u8]] = &[
        SEED_AGENT_MANDATE,
        mandate.owner.as_ref(),
        mandate.agent.as_ref(),
        &[mandate.bump],
    ];
    token::transfer(
        CpiContext::new_with_signer(
            token_program,
            Transfer {
                from: source,
                to: vault,
                authority: mandate.to_account_info(),
            },
            &[seeds],
        ),
        amount,
    )
}

pub fn open(ctx: Context<OpenAgentChannel>, amount: u64, salt: u64, open_slot: u64) -> Result<()> {
    let a = ctx.accounts;
    require!(amount > 0, RelicPayError::InvalidAmount);
    check_not_paused(&a.protocol_config, ctx.program_id)?;
    record_purchase(
        &mut a.mandate,
        amount,
        a.merchant.key(),
        a.owner.is_signer,
        Clock::get()?.unix_timestamp,
    )?;
    apply_tvl_increase(&a.protocol_config, ctx.program_id, amount)?;
    a.channel_tvl.deposited = amount;
    a.channel_tvl.rent_payer = a.agent.key();
    fund(
        &a.mandate,
        a.owner_usdc.to_account_info(),
        a.mandate_usdc.to_account_info(),
        a.token_program.to_account_info(),
        amount,
    )?;
    let mut data = vec![1];
    data.extend_from_slice(&salt.to_le_bytes());
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&GRACE_SECONDS.to_le_bytes());
    data.extend_from_slice(&open_slot.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    channel_cpi(
        a.channel_program.to_account_info(),
        a.mandate.to_account_info(),
        a.owner.key(),
        a.agent.key(),
        a.mandate.bump,
        data,
        vec![
            (a.agent.to_account_info(), true),
            (a.merchant.to_account_info(), false),
            (a.mint.to_account_info(), false),
            (a.agent.to_account_info(), false),
            (a.channel.to_account_info(), true),
            (a.mandate_usdc.to_account_info(), true),
            (a.channel_usdc.to_account_info(), true),
            (a.token_program.to_account_info(), false),
            (a.system_program.to_account_info(), false),
            (a.rent.to_account_info(), false),
            (a.associated_token_program.to_account_info(), false),
            (a.event_authority.to_account_info(), false),
            (a.channel_program.to_account_info(), false),
        ],
        true,
    )
}

pub fn top_up(ctx: Context<TopUpAgentChannel>, amount: u64) -> Result<()> {
    let a = ctx.accounts;
    require!(amount > 0, RelicPayError::InvalidAmount);
    check_not_paused(&a.protocol_config, ctx.program_id)?;
    let ceiling = {
        // Upstream v1 Channel layout: deposit at 12, payer/payee at 88/120.
        let data = a.channel.try_borrow_data()?;
        require!(
            data.len() == 256 && data[..2] == [1, 1],
            RelicPayError::InvalidPaymentChannel
        );
        require!(
            data[88..120] == a.mandate.key().to_bytes()
                && data[120..152] == a.merchant.key().to_bytes(),
            RelicPayError::InvalidPaymentChannel
        );
        u64::from_le_bytes(data[12..20].try_into().unwrap())
            .checked_add(amount)
            .ok_or(RelicPayError::MathOverflow)?
    };
    record_purchase(
        &mut a.mandate,
        amount,
        a.merchant.key(),
        a.owner.is_signer,
        Clock::get()?.unix_timestamp,
    )?;
    require!(
        ceiling <= a.mandate.per_purchase_cap,
        RelicPayError::AgentPurchaseCapExceeded
    );
    require!(
        a.mandate.approval_threshold == 0
            || ceiling <= a.mandate.approval_threshold
            || a.owner.is_signer,
        RelicPayError::OwnerApprovalRequired
    );
    apply_tvl_increase(&a.protocol_config, ctx.program_id, amount)?;
    a.channel_tvl.deposited = ceiling;
    fund(
        &a.mandate,
        a.owner_usdc.to_account_info(),
        a.mandate_usdc.to_account_info(),
        a.token_program.to_account_info(),
        amount,
    )?;
    let mut data = vec![3];
    data.extend_from_slice(&amount.to_le_bytes());
    channel_cpi(
        a.channel_program.to_account_info(),
        a.mandate.to_account_info(),
        a.owner.key(),
        a.agent.key(),
        a.mandate.bump,
        data,
        vec![
            (a.channel.to_account_info(), true),
            (a.mandate_usdc.to_account_info(), true),
            (a.channel_usdc.to_account_info(), true),
            (a.mint.to_account_info(), false),
            (a.token_program.to_account_info(), false),
        ],
        true,
    )
}

fn channel_has_distributed(channel: &AccountInfo) -> Result<bool> {
    if channel.owner == &System::id() && channel.data_is_empty() {
        // The receipt exists only after upstream open; only upstream can close that PDA.
        return Ok(true);
    }
    if channel.owner != &CHANNEL_PROGRAM {
        return Ok(false);
    }
    let data = channel.try_borrow_data()?;
    Ok(data.len() == 256 && data[..2] == [1, 1] && data[3] == 3)
}

pub fn release_tvl(ctx: Context<ReleaseAgentChannelTvl>) -> Result<()> {
    let a = ctx.accounts;
    require!(
        channel_has_distributed(&a.channel)?,
        RelicPayError::PaymentChannelNotDistributed
    );
    apply_tvl_decrease(&a.protocol_config, ctx.program_id, a.channel_tvl.deposited)
}

pub fn request_close(ctx: Context<RequestAgentChannelClose>) -> Result<()> {
    let a = ctx.accounts;
    channel_cpi(
        a.channel_program.to_account_info(),
        a.mandate.to_account_info(),
        a.owner.key(),
        a.agent.key(),
        ctx.bumps.mandate,
        vec![5],
        vec![(a.channel.to_account_info(), true)],
        false,
    )
}

pub fn recover_refund(ctx: Context<RecoverAgentChannelRefund>) -> Result<()> {
    let a = ctx.accounts;
    let owner = a.owner.key();
    let agent = a.agent.key();
    let seeds: &[&[u8]] = &[
        SEED_AGENT_MANDATE,
        owner.as_ref(),
        agent.as_ref(),
        &[ctx.bumps.mandate],
    ];
    token::transfer(
        CpiContext::new_with_signer(
            a.token_program.to_account_info(),
            Transfer {
                from: a.mandate_usdc.to_account_info(),
                to: a.owner_usdc.to_account_info(),
                authority: a.mandate.to_account_info(),
            },
            &[seeds],
        ),
        a.mandate_usdc.amount,
    )
}

#[derive(Accounts)]
pub struct OpenAgentChannel<'info> {
    #[account(mut, seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), agent.key().as_ref()], bump = mandate.bump, has_one = owner, has_one = agent)]
    pub mandate: Box<Account<'info, AgentMandate>>,
    /// CHECK: Has-one constraint; may co-sign for a ceiling above the approval threshold.
    pub owner: UncheckedAccount<'info>,
    #[account(mut)]
    pub agent: Signer<'info>,
    /// CHECK: Checked against the mandate's allowlist and bound as the sole payee by the channel program.
    pub merchant: UncheckedAccount<'info>,
    pub mint: Account<'info, Mint>,
    #[account(mut, address = mandate.owner_usdc @ RelicPayError::MandateTokenAccountMismatch, token::mint = mint, token::authority = owner)]
    pub owner_usdc: Box<Account<'info, TokenAccount>>,
    #[account(init_if_needed, payer = agent, associated_token::mint = mint, associated_token::authority = mandate)]
    pub mandate_usdc: Box<Account<'info, TokenAccount>>,
    /// CHECK: Initialized and PDA-validated by the channel program.
    #[account(mut)]
    pub channel: UncheckedAccount<'info>,
    /// CHECK: Initialized and ATA-validated by the channel program.
    #[account(mut)]
    pub channel_usdc: UncheckedAccount<'info>,
    /// CHECK: Derived and validated by the channel program.
    pub event_authority: UncheckedAccount<'info>,
    /// CHECK: Only the pinned executable channel program can be invoked.
    #[account(address = CHANNEL_PROGRAM, executable)]
    pub channel_program: UncheckedAccount<'info>,
    #[account(init, payer = agent, space = 8 + AgentChannelTvl::INIT_SPACE, seeds = [SEED_CHANNEL_TVL, channel.key().as_ref()], bump)]
    pub channel_tvl: Box<Account<'info, AgentChannelTvl>>,
    /// CHECK: Must be initialized so every funded channel amount is accounted for.
    #[account(mut, seeds = [SEED_PROTOCOL_CONFIG], bump, owner = crate::ID)]
    pub protocol_config: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct TopUpAgentChannel<'info> {
    #[account(mut, seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), agent.key().as_ref()], bump = mandate.bump, has_one = owner, has_one = agent)]
    pub mandate: Box<Account<'info, AgentMandate>>,
    /// CHECK: Has-one constraint; may co-sign for a ceiling above the approval threshold.
    pub owner: UncheckedAccount<'info>,
    pub agent: Signer<'info>,
    /// CHECK: Checked against both the channel payee and the mandate's allowlist.
    pub merchant: UncheckedAccount<'info>,
    pub mint: Account<'info, Mint>,
    #[account(mut, address = mandate.owner_usdc @ RelicPayError::MandateTokenAccountMismatch, token::mint = mint, token::authority = owner)]
    pub owner_usdc: Box<Account<'info, TokenAccount>>,
    #[account(mut, associated_token::mint = mint, associated_token::authority = mandate)]
    pub mandate_usdc: Box<Account<'info, TokenAccount>>,
    /// CHECK: Owner validated here; channel fields and PDA validated by upstream.
    #[account(mut, owner = CHANNEL_PROGRAM)]
    pub channel: UncheckedAccount<'info>,
    /// CHECK: ATA-validated by the channel program.
    #[account(mut)]
    pub channel_usdc: UncheckedAccount<'info>,
    /// CHECK: Only the pinned executable channel program can be invoked.
    #[account(address = CHANNEL_PROGRAM, executable)]
    pub channel_program: UncheckedAccount<'info>,
    #[account(mut, seeds = [SEED_CHANNEL_TVL, channel.key().as_ref()], bump)]
    pub channel_tvl: Account<'info, AgentChannelTvl>,
    /// CHECK: Seed-checked initialized config; updated by the shared TVL helper.
    #[account(mut, seeds = [SEED_PROTOCOL_CONFIG], bump, owner = crate::ID)]
    pub protocol_config: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct ReleaseAgentChannelTvl<'info> {
    /// CHECK: Bound to the RelicPay receipt; terminal status validated in the handler.
    pub channel: UncheckedAccount<'info>,
    #[account(mut, seeds = [SEED_CHANNEL_TVL, channel.key().as_ref()], bump, has_one = rent_payer, close = rent_payer)]
    pub channel_tvl: Account<'info, AgentChannelTvl>,
    /// CHECK: Receipt's recorded rent payer; receives only the receipt's lamports.
    #[account(mut)]
    pub rent_payer: UncheckedAccount<'info>,
    /// CHECK: Seed-checked initialized config; updated by the shared TVL helper.
    #[account(mut, seeds = [SEED_PROTOCOL_CONFIG], bump, owner = crate::ID)]
    pub protocol_config: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct RequestAgentChannelClose<'info> {
    /// CHECK: Only the owner can sign for this derivation, even after mandate deletion.
    #[account(seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), agent.key().as_ref()], bump)]
    pub mandate: UncheckedAccount<'info>,
    pub owner: Signer<'info>,
    /// CHECK: Used solely to derive the mandate PDA.
    pub agent: UncheckedAccount<'info>,
    /// CHECK: Owner validated here; upstream verifies the mandate is the recorded payer.
    #[account(mut, owner = CHANNEL_PROGRAM)]
    pub channel: UncheckedAccount<'info>,
    /// CHECK: Only the pinned executable channel program can be invoked.
    #[account(address = CHANNEL_PROGRAM, executable)]
    pub channel_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct RecoverAgentChannelRefund<'info> {
    /// CHECK: Only the owner can sign for this derivation, even after mandate deletion.
    #[account(seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), agent.key().as_ref()], bump)]
    pub mandate: UncheckedAccount<'info>,
    pub owner: Signer<'info>,
    /// CHECK: Used solely to derive the mandate PDA.
    pub agent: UncheckedAccount<'info>,
    pub mint: Account<'info, Mint>,
    #[account(mut, token::mint = mint, token::authority = owner)]
    pub owner_usdc: Account<'info, TokenAccount>,
    #[account(mut, associated_token::mint = mint, associated_token::authority = mandate)]
    pub mandate_usdc: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tvl_release_requires_a_distributed_or_deallocated_channel() {
        let key = Pubkey::new_unique();
        let is_terminal = |owner: &Pubkey, data: &mut [u8]| {
            channel_has_distributed(&AccountInfo::new(
                &key, false, false, &mut 0, data, owner, false, 0,
            ))
            .unwrap()
        };
        let mut data = [0; 256];
        data[..2].copy_from_slice(&[1, 1]);
        for status in [0, 1, 2] {
            data[3] = status;
            assert!(!is_terminal(&CHANNEL_PROGRAM, &mut data));
        }
        data[3] = 3;
        assert!(is_terminal(&CHANNEL_PROGRAM, &mut data));
        assert!(!is_terminal(&Pubkey::new_unique(), &mut data));
        assert!(!is_terminal(&System::id(), &mut data));
        assert!(is_terminal(&System::id(), &mut []));
    }
}
