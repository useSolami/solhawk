use solana_sdk::pubkey::Pubkey;

pub use sol_trade_sdk::instruction::utils::pumpfun::fetch_bonding_curve_account;

const PUMPFUN: Pubkey =
    solana_sdk::pubkey!("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");

#[derive(Clone, Debug)]
pub struct TokenMeta {
    pub name: String,
    pub symbol: String,
}

pub fn derive_creator_vault(bonding_curve: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[b"creator-vault", bonding_curve.as_ref()],
        &PUMPFUN,
    )
    .0
}
