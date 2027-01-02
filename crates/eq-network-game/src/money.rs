//! The player's coins and moving them: the player picks coins up from the
//! purse onto the cursor and puts them down in the purse, the bank or a give
//! or trade window (`OP_MoveCoin`). Servers answer no move, and say what the
//! purse holds only now and then, so a [`Wallet`](crate::money::Wallet)
//! keeps the coins where the player put them, as the Titanium client does.
//!
//! Layout reference: `EQEmu`'s Titanium `MoveCoin_Struct`
//! (`common/patches/titanium_structs.h`) and `Client::OPMoveCoin`
//! (`zone/client_process.cpp`), which converts between kinds and never takes
//! more than a place holds; `Client::TakeMoneyFromPP` and
//! `Client::AddMoneyToPP` (`zone/client.cpp`) for purchases and loot.
use crate::read::{half, word};
use crate::{command::EncodedCommand, world::Coins};
use anyhow::{ensure, Result};
use serde::Serialize;

/// `OP_MoveCoin`: coins moved between two places.
pub const MOVE_OPCODE: u16 = 0x7657;
/// `EQMac`'s `OP_MoveCoin` (TAKP `utils/patches/patch_Mac.conf` lists
/// 0x412d, its bytes swapped).
pub const EQMAC_MOVE_OPCODE: u16 = 0x2d41;
/// `RoF2`'s `OP_MoveCoin` (`utils/patches/patch_RoF2.conf`). Its patch
/// leaves `MoveCoin_Struct` untranslated, so the body is Titanium's
/// (inferred from `EQEmu`'s source).
pub const ROF2_MOVE_OPCODE: u16 = 0x0bcf;

/// A kind of coin.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Coin {
    /// Platinum, worth 1000 copper.
    Platinum,
    /// Gold, worth 100 copper.
    Gold,
    /// Silver, worth 10 copper.
    Silver,
    /// Copper.
    Copper,
}

impl Coin {
    /// Every kind, as the purse lists them.
    pub const ALL: [Self; 4] = [Self::Platinum, Self::Gold, Self::Silver, Self::Copper];

    /// Its worth in copper.
    #[must_use]
    pub const fn copper(self) -> u32 {
        match self {
            Self::Platinum => 1000,
            Self::Gold => 100,
            Self::Silver => 10,
            Self::Copper => 1,
        }
    }

    /// The kind a server's number (`COINTYPE_*`) names.
    #[must_use]
    pub const fn from_wire(number: u32) -> Option<Self> {
        Some(match number {
            0 => Self::Copper,
            1 => Self::Silver,
            2 => Self::Gold,
            3 => Self::Platinum,
            _ => return None,
        })
    }

    /// The servers' number for it (`COINTYPE_*`).
    const fn wire(self) -> u32 {
        match self {
            Self::Copper => 0,
            Self::Silver => 1,
            Self::Gold => 2,
            Self::Platinum => 3,
        }
    }
}

/// Where coins are.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
pub enum CoinPlace {
    /// On the cursor.
    Cursor,
    /// In the purse.
    Purse,
    /// In the personal bank, while a banker is near.
    Bank,
    /// In the open give or trade window.
    Trade,
}

impl CoinPlace {
    /// The servers' number for it.
    const fn wire(self) -> u32 {
        match self {
            Self::Cursor => 0,
            Self::Purse => 1,
            Self::Bank => 2,
            Self::Trade => 3,
        }
    }
}

/// Coins moved from one place to another, changing kind on the way as the
/// bank's exchange does.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CoinTransfer {
    /// Where they come from.
    pub from: CoinPlace,
    /// Where they go.
    pub to: CoinPlace,
    /// Their kind where they come from.
    pub coin: Coin,
    /// Their kind where they go.
    pub into: Coin,
    /// How many of `coin` the player moves.
    pub amount: u32,
}

impl CoinTransfer {
    /// What leaves and what arrives, as servers count it: only whole coins of
    /// the destination's kind arrive, and only what they are worth leaves.
    /// Moving 11 gold into platinum takes 10 gold and adds 1 platinum.
    #[must_use]
    pub fn amounts(&self) -> (u32, u32) {
        let (from, to) = (u64::from(self.coin.copper()), u64::from(self.into.copper()));
        let added = u64::from(self.amount) * from / to;
        let taken = added * to / from;
        // Neither is more than the amount's worth in the smaller coin, which a
        // purse never holds past u32.
        (
            u32::try_from(taken).unwrap_or(u32::MAX),
            u32::try_from(added).unwrap_or(u32::MAX),
        )
    }

    /// The packet for the move.
    ///
    /// # Errors
    /// Rejects a move of nothing, one that stays where it is, and amounts the
    /// servers' signed field cannot carry.
    pub fn encode(&self) -> Result<EncodedCommand> {
        Ok(EncodedCommand {
            opcode: MOVE_OPCODE,
            body: self.body()?,
        })
    }

    /// `EQMac`'s packet for the move: the same five signed words, which
    /// TAKP reads as they come (`MoveCoin_Struct`, untranslated by the Mac
    /// patch; `Client::OPMoveCoin` numbers the places as Titanium's servers
    /// do, with no shared bank).
    ///
    /// # Errors
    /// Rejects what [`CoinTransfer::encode`] does.
    pub fn encode_eqmac(&self) -> Result<EncodedCommand> {
        Ok(EncodedCommand {
            opcode: EQMAC_MOVE_OPCODE,
            body: self.body()?,
        })
    }

    /// `RoF2`'s packet for the move: the same five signed words under its
    /// own opcode.
    ///
    /// # Errors
    /// Rejects what [`CoinTransfer::encode`] does.
    pub fn encode_rof2(&self) -> Result<EncodedCommand> {
        Ok(EncodedCommand {
            opcode: ROF2_MOVE_OPCODE,
            body: self.body()?,
        })
    }

    /// Where from and to, the two kinds and the amount, as signed words.
    fn body(self) -> Result<Vec<u8>> {
        ensure!(self.amount > 0, "move at least one coin");
        ensure!(
            self.from != self.to || self.coin != self.into,
            "coins must go somewhere"
        );
        let amount = i32::try_from(self.amount)?;
        let mut body = Vec::with_capacity(20);
        for value in [
            self.from.wire(),
            self.to.wire(),
            self.coin.wire(),
            self.into.wire(),
        ] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        body.extend_from_slice(&amount.to_le_bytes());
        Ok(body)
    }
}

/// Coins of one kind destroyed from the cursor: a move to the servers'
/// slot -1, which `EQEmu`'s and TAKP's `Client::OPMoveCoin` take from the
/// source and add nowhere. That the Titanium program sends it this way, from
/// the cursor with the same kind on both sides, is inferred (checklist
/// 6.512, read R49-11).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CoinDestroy {
    /// Their kind.
    pub coin: Coin,
    /// How many.
    pub amount: u32,
}

impl CoinDestroy {
    /// The servers' slot for destroyed coins.
    const DESTROYED: i32 = -1;

    /// The packet for it.
    ///
    /// # Errors
    /// Rejects nothing destroyed and amounts the signed field cannot carry.
    pub fn encode(&self) -> Result<EncodedCommand> {
        Ok(EncodedCommand {
            opcode: MOVE_OPCODE,
            body: self.body()?,
        })
    }

    /// `EQMac`'s packet for it: the same five signed words.
    ///
    /// # Errors
    /// Rejects what [`CoinDestroy::encode`] does.
    pub fn encode_eqmac(&self) -> Result<EncodedCommand> {
        Ok(EncodedCommand {
            opcode: EQMAC_MOVE_OPCODE,
            body: self.body()?,
        })
    }

    fn body(self) -> Result<Vec<u8>> {
        ensure!(self.amount > 0, "destroy at least one coin");
        let amount = i32::try_from(self.amount)?;
        let mut body = Vec::with_capacity(20);
        for value in [
            CoinPlace::Cursor.wire().cast_signed(),
            Self::DESTROYED,
            self.coin.wire().cast_signed(),
            self.coin.wire().cast_signed(),
            amount,
        ] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        Ok(body)
    }
}

/// Where the player's coins are. Servers answer no coin move, so whoever
/// sends the moves keeps this, as the Titanium client does; a money update
/// replaces the purse.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Wallet {
    /// The purse, once admission has said what it holds.
    pub purse: Option<Coins>,
    /// On the cursor.
    pub cursor: Coins,
    /// In the bank, once admission has said.
    pub bank: Option<Coins>,
    /// What the player put in the open give or trade window.
    pub given: Coins,
    /// What the other player put in the trade.
    pub offered: Coins,
}

impl Wallet {
    /// The coins in a place, where they are known.
    #[must_use]
    pub const fn get(&self, place: CoinPlace) -> Option<Coins> {
        match place {
            CoinPlace::Purse => self.purse,
            CoinPlace::Cursor => Some(self.cursor),
            CoinPlace::Bank => self.bank,
            CoinPlace::Trade => Some(self.given),
        }
    }

    fn place(&mut self, place: CoinPlace) -> Option<&mut Coins> {
        match place {
            CoinPlace::Purse => self.purse.as_mut(),
            CoinPlace::Cursor => Some(&mut self.cursor),
            CoinPlace::Bank => self.bank.as_mut(),
            CoinPlace::Trade => Some(&mut self.given),
        }
    }

    /// Destroys coins from the cursor, as the servers take them.
    ///
    /// # Errors
    /// Refuses nothing, more than the cursor holds, and amounts the servers'
    /// signed count cannot carry.
    pub fn destroy(&mut self, destroy: CoinDestroy) -> Result<(), &'static str> {
        if destroy.amount == 0 {
            return Err("Destroy at least one coin");
        }
        if i32::try_from(destroy.amount).is_err() {
            return Err("Too many coins for one move");
        }
        let held = self.cursor.of_mut(destroy.coin);
        if *held < destroy.amount {
            return Err("You do not have that many coins there");
        }
        *held -= destroy.amount;
        Ok(())
    }

    /// Moves coins as servers count them ([`CoinTransfer::amounts`]).
    ///
    /// # Errors
    /// Refuses a move that moves nothing, or whose source does not hold
    /// what it takes or whose destination is not known yet; servers log
    /// such a move as a possible hack. Also refuses one that would leave a
    /// place holding more of a kind than the servers' signed count can:
    /// TAKP kicks for it (`Client::OPMoveCoin`), and `EQEmu`'s count would
    /// wrap, since its overflow check compares in 64 bits.
    pub fn apply(&mut self, transfer: CoinTransfer) -> Result<(), &'static str> {
        if transfer.from == transfer.to && transfer.coin == transfer.into {
            return Err("Coins must go somewhere");
        }
        if i32::try_from(transfer.amount).is_err() {
            return Err("Too many coins for one move");
        }
        let (taken, added) = transfer.amounts();
        if taken == 0 {
            return Err("Too few coins to change into that kind");
        }
        if self
            .get(transfer.from)
            .is_none_or(|coins| coins.of(transfer.coin) < transfer.amount)
        {
            return Err("You do not have that many coins there");
        }
        let Some(destination) = self.get(transfer.to) else {
            return Err("Those coins are not known yet");
        };
        // TAKP counts the destination before the source gives anything up.
        if u64::from(destination.of(transfer.into)) + u64::from(added)
            > u64::from(i32::MAX.unsigned_abs())
        {
            return Err("That place cannot hold so many coins");
        }
        if let Some(from) = self.place(transfer.from) {
            *from.of_mut(transfer.coin) -= taken;
        }
        if let Some(to) = self.place(transfer.to) {
            *to.of_mut(transfer.into) = to.of(transfer.into).saturating_add(added);
        }
        Ok(())
    }

    /// Adds coins looted from a corpse to the purse kind by kind, as servers
    /// do without a money update (`EQEmu`'s four-kind
    /// `Client::AddMoneyToPP`).
    pub fn add_to_purse(&mut self, coins: Coins) {
        if let Some(purse) = self.purse.as_mut() {
            for coin in Coin::ALL {
                *purse.of_mut(coin) = purse.of(coin).saturating_add(coins.of(coin));
            }
        }
    }

    /// Takes a purchase's price from the purse as `EQEmu` does without a
    /// money update (`Client::TakeMoneyFromPP`): copper first, then each
    /// larger kind in turn, the coins that cover what is still owed coming
    /// back as change in their own and smaller kinds. The kinds matter: a
    /// coin move the server's purse cannot cover is logged as a hack. A
    /// purse holding less than the price is emptied, as it was wrong already
    /// and too few is safer than coins the server does not have.
    pub fn pay(&mut self, price: u64) {
        const SMALLEST_FIRST: [Coin; 4] = [Coin::Copper, Coin::Silver, Coin::Gold, Coin::Platinum];
        let Some(purse) = self.purse.as_mut() else {
            return;
        };
        let mut owed = price;
        for (index, coin) in SMALLEST_FIRST.into_iter().enumerate() {
            let pile = u64::from(purse.of(coin)) * u64::from(coin.copper());
            *purse.of_mut(coin) = 0;
            if pile > owed {
                let mut change = pile - owed;
                for smaller in SMALLEST_FIRST.iter().take(index + 1).rev() {
                    let worth = u64::from(smaller.copper());
                    let count = u32::try_from(change / worth).unwrap_or(u32::MAX);
                    *purse.of_mut(*smaller) = purse.of(*smaller).saturating_add(count);
                    change %= worth;
                }
                return;
            }
            owed -= pile;
        }
    }
}

impl Coins {
    /// A value in copper as servers add it to a purse
    /// (`Client::AddMoneyToPP`): platinum first, then gold, silver and
    /// copper.
    #[must_use]
    pub const fn from_copper(copper: u32) -> Self {
        Self {
            platinum: copper / 1000,
            gold: copper % 1000 / 100,
            silver: copper % 100 / 10,
            copper: copper % 10,
        }
    }

    /// How many of one kind.
    #[must_use]
    pub const fn of(&self, coin: Coin) -> u32 {
        match coin {
            Coin::Platinum => self.platinum,
            Coin::Gold => self.gold,
            Coin::Silver => self.silver,
            Coin::Copper => self.copper,
        }
    }

    /// The count of one kind, to change.
    pub fn of_mut(&mut self, coin: Coin) -> &mut u32 {
        match coin {
            Coin::Platinum => &mut self.platinum,
            Coin::Gold => &mut self.gold,
            Coin::Silver => &mut self.silver,
            Coin::Copper => &mut self.copper,
        }
    }

    /// Whether there are none of any kind.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.platinum == 0 && self.gold == 0 && self.silver == 0 && self.copper == 0
    }
}

/// The coins on the cursor and in the bank, from the Titanium player
/// profile: what the player left there at the last logout.
///
/// # Errors
/// Rejects profiles with an unexpected length.
pub fn titanium_elsewhere(profile: &[u8]) -> Result<(Coins, Coins)> {
    ensure!(profile.len() == 19592, "unexpected Titanium profile layout");
    let coins = |start: usize| -> Result<Coins> {
        Ok(Coins {
            platinum: word(profile, start)?,
            gold: word(profile, start + 4)?,
            silver: word(profile, start + 8)?,
            copper: word(profile, start + 12)?,
        })
    };
    Ok((coins(4444)?, coins(13136)?))
}

/// `EQMac`'s `OP_TradeMoneyUpdate`, which TAKP sends only to say what it
/// added to the player's purse (`utils/patches/patch_Mac.conf` lists 0x413d,
/// its bytes swapped).
pub const EQMAC_PURSE_OPCODE: u16 = 0x3d41;

/// Coins of one kind TAKP added to the player's purse
/// (`TradeMoneyUpdate_Struct`, 8 bytes: the trader, the kind and the amount
/// added), as `Client::SendClientMoneyUpdate` sends them from
/// `Client::AddMoneyToPP`, one per kind: always trader 0, kind 3 for
/// platinum down to 0 for copper. A trade partner's coins travel in
/// `OP_TradeCoins`, so another trader is refused rather than guessed at.
/// TAKP never announces coins it takes.
///
/// # Errors
/// Rejects another length, a trader other than 0, an unknown kind and a
/// negative amount.
pub fn eqmac_purse_addition(body: &[u8]) -> Result<Coins> {
    ensure!(body.len() == 8, "invalid EQMac money update length");
    let trader = half(body, 0)?;
    ensure!(
        trader == 0,
        "EQMac money update names trader {trader}, not the player's purse"
    );
    let coin = match half(body, 2)? {
        3 => Coin::Platinum,
        2 => Coin::Gold,
        1 => Coin::Silver,
        0 => Coin::Copper,
        kind => anyhow::bail!("unknown EQMac coin kind {kind}"),
    };
    let amount = u32::try_from(word(body, 4)?.cast_signed())
        .map_err(|_| anyhow::anyhow!("negative EQMac money update"))?;
    let mut coins = Coins::default();
    *coins.of_mut(coin) = amount;
    Ok(coins)
}

/// The coins the player carries, from `EQMac`'s unpacked profile: four
/// signed 32-bit counts, platinum first, at 2924 (TAKP
/// `common/patches/mac_structs.h` `PlayerProfile_Struct`).
///
/// # Errors
/// Rejects a profile of another size and a count below zero.
pub fn eqmac_coins(profile: &[u8]) -> Result<Coins> {
    eqmac_coins_at(profile, 2924)
}

/// The coins on the cursor and in the bank, from `EQMac`'s unpacked
/// profile: the bank's at 2940 and the cursor's at 2956, laid out as the
/// carried ones. `EQMac` has no shared bank.
///
/// # Errors
/// Rejects a profile of another size and a count below zero.
pub fn eqmac_elsewhere(profile: &[u8]) -> Result<(Coins, Coins)> {
    Ok((
        eqmac_coins_at(profile, 2956)?,
        eqmac_coins_at(profile, 2940)?,
    ))
}

/// Four signed counts, platinum first, from `start` in `EQMac`'s profile.
fn eqmac_coins_at(profile: &[u8], start: usize) -> Result<Coins> {
    ensure!(
        profile.len() == crate::quarm::PROFILE_SIZE,
        "unexpected EQMac profile layout"
    );
    let coin = |index: usize| {
        u32::try_from(word(profile, start + index * 4)?.cast_signed())
            .map_err(|_| anyhow::anyhow!("negative EQMac coin count"))
    };
    Ok(Coins {
        platinum: coin(0)?,
        gold: coin(1)?,
        silver: coin(2)?,
        copper: coin(3)?,
    })
}

/// What the player does with coins. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. Moving and destroying coins grow stale with age; the banker's
/// change and the group's shares never do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoinCommand {
    /// Move coins between the purse, the cursor, the bank and a trade window.
    Move {
        /// The move.
        transfer: CoinTransfer,
    },
    /// Destroy coins of one kind from the cursor.
    Destroy {
        /// What is destroyed.
        destroy: CoinDestroy,
    },
    /// Ask the banker nearest the player to change the purse's and the
    /// bank's coins into the fewest coins of the largest kinds: the bank
    /// window's Change button.
    Change,
    /// Share coins from the purse with the player's group: `/split`.
    Split {
        /// The coins to share, which leave the purse at once.
        coins: crate::world::Coins,
    },
    /// Share the coins the player loots with their group, or stop:
    /// `/autosplit`.
    SetAutoSplit {
        /// Whether looted coins are shared.
        on: bool,
    },
}

impl CoinCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Move { .. } | Self::Destroy { .. } => true,
            Self::Change | Self::Split { .. } | Self::SetAutoSplit { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Move { .. } => "MoveCoins",
            Self::Destroy { .. } => "DestroyCoins",
            Self::Change => "ChangeCoins",
            Self::Split { .. } => "SplitCoins",
            Self::SetAutoSplit { .. } => "SetAutoSplit",
        }
    }
}

/// What the session tells of the player's coins, each for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum CoinAnswer {
    /// The current purse cannot be established; keep it unknown until an
    /// authoritative purse update or a new admission supplies it.
    PurseUncertain,
    /// The player turned the sharing of looted coins on or off
    /// (`/autosplit`); the server answers nothing.
    AutoSplitSet {
        /// Whether looted coins are now shared.
        on: bool,
    },
    /// A coin move that was not sent, and why.
    Refused {
        /// Why it was not sent.
        reason: String,
        /// The official client's line for it, an `eqstr_us.txt` string ID,
        /// where it says one.
        string_id: Option<u32>,
    },
}

#[cfg(test)]
mod tests;
