//! Testnet chain. Genesis coinbase stays 0 and its 50 EST burn can never be spent.
//! Later blocks pay `block_reward(height)` EST only to the key that mined them.
//! This crate does not move coins between people, escrow anything, or custody keys.

use circuit_pow::{leading_zero_bits, Program, SCRATCH_WORDS};
use lc_core::{verify_bytes, Identity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Founding message (exact owner text).
pub const GENESIS_MSG: &str = include_str!("../FOUNDING.txt");
pub const GENESIS_TIME: u64 = 1_791_764_488; // 2026-10-12T00:21:28Z (BTC tip 971010 observed then)
pub const GENESIS_HEADLINE: &str =
    "btc_height=971010 tip=000000000000000000018dd13274c1a60d382ad2a10e4b6aa175c5cb3f1035d1";
pub const GENESIS_BITS: u32 = 16;
pub const DOMAIN: &str = "lastchange-testnet-block-v1";
/// Spendable value of the genesis coinbase. Asserted in tests. Not a spendable premine.
pub const COINBASE_VALUE: u64 = 0;
/// EST paid to the miner of block 1, then halved every `HALVING_EVERY` blocks.
pub const INITIAL_REWARD: u64 = 50;
pub const HALVING_EVERY: u64 = 525_600;
pub const TARGET_BLOCK_SECS: u64 = 120;
/// CPU miners stay in this window. 22 bits is about two minutes at ~140k circuit-hashes/s.
pub const MIN_BITS: u32 = 8;
pub const MAX_BITS: u32 = 22;

#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    #[error("bad pow")]
    BadPow,
    #[error("bad signature")]
    BadSig,
    #[error("coinbase")]
    BadCoinbase,
    #[error("genesis outputs are unspendable")]
    GenesisUnspendable,
    #[error("block does not extend the tip")]
    BadLink,
    #[error("block time is not after its parent")]
    BadTime,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub version: u32,
    pub prev: String,
    pub merkle_root: String,
    pub time: u64,
    pub bits: u32,
    pub nonce: u64,
    pub circuit_seed: String,
    pub miner_ed: String,
    pub miner_pq: String,
    pub sig: String,
    pub pq_sig: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coinbase {
    /// Spendable coinbase value: ALWAYS 0.
    pub value: u64,
    pub flag: String,
    pub msg: String,
    /// Genesis only: symbolic output, provably unspendable (nothing-up-my-sleeve script).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burn: Option<BurnOutput>,
}

/// A symbolic, permanently unspendable output. The script is `burn:` + sha256(genesis message),
/// which is not a public key: no one has a matching private key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BurnOutput {
    pub amount_est: u64,
    pub script: String,
}

/// Genesis burn amount (symbolic, unspendable by consensus).
pub const GENESIS_BURN_EST: u64 = 50;

pub fn genesis_burn_script() -> String {
    format!(
        "burn:{}",
        hex::encode(Sha256::digest(msg_trimmed().as_bytes()))
    )
}

/// EST paid to the miner of `height`. Height 0 is genesis and pays nothing.
pub fn block_reward(height: u64) -> u64 {
    if height == 0 {
        return 0;
    }
    let era = (height - 1) / HALVING_EVERY;
    if era >= 63 {
        return 0;
    }
    INITIAL_REWARD >> era
}

/// One-time child seed for the coinbase at `height`. Not a reused identity.
pub fn onetime_master(master: &[u8; 32], height: u64) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"lastchange-onetime-v1");
    hasher.update(master);
    hasher.update(height.to_le_bytes());
    hasher.finalize().into()
}

pub fn onetime_identity(master: &[u8; 32], height: u64) -> Identity {
    Identity::from_master(&onetime_master(master, height))
}

fn legal_reward(value: u64) -> bool {
    if value == 0 {
        return true;
    }
    let mut reward = INITIAL_REWARD;
    while reward > 0 {
        if value == reward {
            return true;
        }
        reward >>= 1;
    }
    false
}

fn bits_from_work(work: u128) -> u32 {
    if work <= 1 {
        return 1;
    }
    127 - work.leading_zeros()
}

/// Consensus rule: outputs created by the genesis block are never added to any
/// spendable set. Any future transaction referencing them is invalid.
pub fn validate_spend_ref(referenced_block_hash: &str) -> Result<(), ChainError> {
    if referenced_block_hash == genesis_hash() {
        return Err(ChainError::GenesisUnspendable);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub header: Header,
    pub coinbase: Coinbase,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitView {
    pub seed: String,
    pub gates: usize,
    pub hash_order: Vec<String>,
    pub bits: u32,
    pub work_bits: u32,
}

const HASH_NAMES: [&str; 4] = ["sha256", "sha512", "sha3-256", "blake3"];

impl Header {
    pub fn preimage(&self) -> Vec<u8> {
        format!(
            "v{}|{}|{}|{}|{}|{}|{}|{}",
            self.version,
            self.prev,
            self.merkle_root,
            self.time,
            self.bits,
            self.circuit_seed,
            self.miner_ed,
            self.miner_pq
        )
        .into_bytes()
    }
    pub fn hash(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.preimage());
        h.update(self.nonce.to_le_bytes());
        hex::encode(h.finalize())
    }
    fn pow_seed(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"lastchange-testnet-pow-v1|");
        h.update(self.preimage());
        h.finalize().into()
    }
    pub fn work_bits(&self) -> u32 {
        let mut s = Box::new([0u64; SCRATCH_WORDS]);
        leading_zero_bits(&Program::generate(self.pow_seed()).hash(self.nonce, &mut s))
    }
    pub fn circuit_view(&self) -> CircuitView {
        let prog = Program::generate(self.pow_seed());
        CircuitView {
            seed: hex::encode(self.pow_seed()),
            gates: prog.gates.len(),
            hash_order: prog
                .order
                .iter()
                .map(|i| HASH_NAMES[*i as usize].to_string())
                .collect(),
            bits: self.bits,
            work_bits: self.work_bits(),
        }
    }
    pub fn verify_pow(&self) -> Result<(), ChainError> {
        if self.work_bits() < self.bits {
            return Err(ChainError::BadPow);
        }
        Ok(())
    }
    pub fn verify_sig(&self) -> Result<(), ChainError> {
        verify_bytes(
            DOMAIN,
            &self.preimage(),
            &self.miner_ed,
            &self.miner_pq,
            &self.sig,
            &self.pq_sig,
        )
        .map_err(|_| ChainError::BadSig)
    }
}

impl Block {
    pub fn validate(&self) -> Result<(), ChainError> {
        let is_genesis = self.header.prev == "0".repeat(64);
        if is_genesis {
            if self.coinbase.value != COINBASE_VALUE {
                return Err(ChainError::BadCoinbase);
            }
            if !self.coinbase.flag.contains("value: disabled") {
                return Err(ChainError::BadCoinbase);
            }
            match &self.coinbase.burn {
                Some(b)
                    if b.amount_est == GENESIS_BURN_EST && b.script == genesis_burn_script() => {}
                _ => return Err(ChainError::BadCoinbase),
            }
        } else if self.coinbase.burn.is_some()
            || !self.coinbase.flag.contains("est-reward")
            || !legal_reward(self.coinbase.value)
        {
            return Err(ChainError::BadCoinbase);
        }
        self.header.verify_pow()?;
        self.header.verify_sig()?;
        Ok(())
    }
}

fn msg_trimmed() -> &'static str {
    GENESIS_MSG.trim()
}

/// Mine genesis once (build tool). Deterministic miner seed [7;32].
pub fn mine_genesis(bits: u32) -> Block {
    let id = Identity::from_master(&[7u8; 32]);
    let full_msg = format!("{} | {}", msg_trimmed(), GENESIS_HEADLINE);
    let merkle = hex::encode(Sha256::digest(format!("coinbase|0|{full_msg}").as_bytes()));
    let mut hdr = Header {
        version: 1,
        prev: "0".repeat(64),
        merkle_root: merkle,
        time: GENESIS_TIME,
        bits,
        nonce: 0,
        circuit_seed: hex::encode(Sha256::digest(b"lastchange-genesis-seed")),
        miner_ed: id.public_hex(),
        miner_pq: id.pq_public_hex(),
        sig: String::new(),
        pq_sig: String::new(),
    };
    let (sig, pq) = id.sign_bytes(DOMAIN, &hdr.preimage());
    hdr.sig = sig;
    hdr.pq_sig = pq;
    let pow_seed = hdr.pow_seed();
    let prog = Program::generate(pow_seed);
    let mut scratch = Box::new([0u64; SCRATCH_WORDS]);
    hdr.nonce = (0u64..)
        .find(|&n| leading_zero_bits(&prog.hash(n, &mut scratch)) >= bits)
        .unwrap();
    Block {
        header: hdr,
        coinbase: Coinbase {
            value: COINBASE_VALUE,
            flag: "value: disabled (design-only)".into(),
            msg: full_msg,
            burn: Some(BurnOutput {
                amount_est: GENESIS_BURN_EST,
                script: genesis_burn_script(),
            }),
        },
    }
}

pub fn genesis() -> Block {
    let b: Block = serde_json::from_str(include_str!("../genesis.json")).expect("genesis.json");
    b
}

pub fn genesis_hash() -> String {
    include_str!("../genesis.hash").trim().to_string()
}

/// Local chain state: tip is genesis until more blocks exist.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalChain {
    pub genesis_hash: String,
    pub tip_hash: String,
    pub height: u64,
    pub blocks: Vec<Block>,
}

impl LocalChain {
    pub fn from_genesis() -> Self {
        let g = genesis();
        let h = g.header.hash();
        Self {
            genesis_hash: h.clone(),
            tip_hash: h,
            height: 0,
            blocks: vec![g],
        }
    }
    pub fn save(&self, dir: &Path) -> Result<(), ChainError> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("chain.json"), serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
    pub fn load_or_init(dir: &Path) -> Result<Self, ChainError> {
        let p = dir.join("chain.json");
        if p.exists() {
            Ok(serde_json::from_str(&std::fs::read_to_string(p)?)?)
        } else {
            let c = Self::from_genesis();
            c.save(dir)?;
            Ok(c)
        }
    }
    pub fn block_by_hash(&self, hash: &str) -> Option<&Block> {
        self.blocks.iter().find(|b| b.header.hash() == hash)
    }

    /// Sum of coinbases paid to this exact one-time key. Genesis pays nothing.
    pub fn balance_of(&self, miner_ed: &str) -> u64 {
        self.blocks
            .iter()
            .enumerate()
            .filter(|(height, block)| *height > 0 && block.header.miner_ed == miner_ed)
            .map(|(_, block)| block.coinbase.value)
            .sum()
    }

    /// Sum of this wallet's one-time coinbases. The long-term key is not on the chain.
    pub fn balance_of_master(&self, master: &[u8; 32]) -> u64 {
        self.blocks
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(height, block)| {
                onetime_identity(master, *height as u64).public_hex() == block.header.miner_ed
            })
            .map(|(_, block)| block.coinbase.value)
            .sum()
    }

    /// Next proof-of-work target, clamped so a normal CPU can still find blocks.
    pub fn next_bits(&self) -> u32 {
        let work: Vec<u128> = self
            .blocks
            .iter()
            .map(|block| 1u128 << block.header.bits.min(40))
            .collect();
        let times: Vec<u64> = self.blocks.iter().map(|block| block.header.time).collect();
        let next = circuit_pow::lwma_next(&times, &work, TARGET_BLOCK_SECS);
        bits_from_work(next).clamp(MIN_BITS, MAX_BITS)
    }

    /// Build and mine the next block. The subsidy goes to a one-time key derived
    /// from `master`. The long-term key is not written on the block.
    pub fn mine_on_tip(
        &self,
        master: &[u8; 32],
        bits: u32,
        time: u64,
    ) -> Result<Block, ChainError> {
        let parent = self.blocks.last().expect("chain has genesis");
        if time <= parent.header.time {
            return Err(ChainError::BadTime);
        }
        let height = self.height + 1;
        let id = onetime_identity(master, height);
        let reward = block_reward(height);
        let msg = format!("est-reward height {height}");
        let merkle = hex::encode(Sha256::digest(
            format!("coinbase|{reward}|{msg}|{}", id.public_hex()).as_bytes(),
        ));
        let mut hdr = Header {
            version: 1,
            prev: self.tip_hash.clone(),
            merkle_root: merkle,
            time,
            bits,
            nonce: 0,
            circuit_seed: hex::encode(Sha256::digest(
                format!("lc-seed|{height}|{}", self.tip_hash).as_bytes(),
            )),
            miner_ed: id.public_hex(),
            miner_pq: id.pq_public_hex(),
            sig: String::new(),
            pq_sig: String::new(),
        };
        let (sig, pq) = id.sign_bytes(DOMAIN, &hdr.preimage());
        hdr.sig = sig;
        hdr.pq_sig = pq;
        let prog = Program::generate(hdr.pow_seed());
        let mut scratch = Box::new([0u64; SCRATCH_WORDS]);
        hdr.nonce = (0u64..)
            .find(|&n| leading_zero_bits(&prog.hash(n, &mut scratch)) >= bits)
            .expect("a finite nonce satisfies the target");
        Ok(Block {
            header: hdr,
            coinbase: Coinbase {
                value: reward,
                flag: "est-reward".into(),
                msg,
                burn: None,
            },
        })
    }

    /// Accept a block only if it extends this tip and pays exactly the schedule.
    pub fn append(&mut self, block: Block) -> Result<(), ChainError> {
        let height = self.height + 1;
        if block.header.prev != self.tip_hash {
            return Err(ChainError::BadLink);
        }
        let parent_time = self.blocks.last().expect("chain has genesis").header.time;
        if block.header.time <= parent_time {
            return Err(ChainError::BadTime);
        }
        if block.coinbase.value != block_reward(height)
            || block.coinbase.burn.is_some()
            || !block.coinbase.flag.contains("est-reward")
        {
            return Err(ChainError::BadCoinbase);
        }
        block.header.verify_pow()?;
        block.header.verify_sig()?;
        let hash = block.header.hash();
        self.blocks.push(block);
        self.height = height;
        self.tip_hash = hash;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn founding_text_exact() {
        assert_eq!(
            msg_trimmed(),
            "Last-change genesis. Buying and selling here is not bound to any third party: anyone can sell anything to anyone, and no one else needs to know who they are. For Satoshi Nakamoto, who stepped out of the light so that no one would need to be trusted, and showed that power shared by everyone belongs to no one. 50 EST locked forever, spendable by no one."
        );
    }
    #[test]
    fn coinbase_zero_and_genesis_valid() {
        assert_eq!(COINBASE_VALUE, 0);
        let g = genesis();
        g.validate().unwrap();
        assert_eq!(g.coinbase.value, 0);
        assert!(g.coinbase.msg.contains(msg_trimmed()));
        assert_eq!(g.header.hash(), genesis_hash());
        assert_eq!(g.header.prev, "0".repeat(64));
        let mut bad = g.clone();
        bad.coinbase.value = 1;
        assert!(matches!(bad.validate(), Err(ChainError::BadCoinbase)));
    }
    #[test]
    fn genesis_burn_is_unspendable() {
        let g = genesis();
        let b = g.coinbase.burn.as_ref().expect("burn output");
        assert_eq!(b.amount_est, 50);
        assert_eq!(b.script, genesis_burn_script());
        assert!(g
            .coinbase
            .msg
            .contains("50 EST locked forever, spendable by no one."));
        // any reference to genesis outputs is invalid
        assert!(matches!(
            validate_spend_ref(&genesis_hash()),
            Err(ChainError::GenesisUnspendable)
        ));
        assert!(validate_spend_ref(&"ab".repeat(32)).is_ok());
        // a burn on a non-genesis block, or a different amount, is rejected
        let mut bad = g.clone();
        bad.coinbase.burn.as_mut().unwrap().amount_est = 51;
        assert!(matches!(bad.validate(), Err(ChainError::BadCoinbase)));
    }
    #[test]
    fn local_chain_height_zero() {
        let c = LocalChain::from_genesis();
        assert_eq!(c.height, 0);
        assert_eq!(c.tip_hash, genesis_hash());
        assert_eq!(c.balance_of("no-one"), 0);
    }

    #[test]
    fn reward_schedule_halves() {
        assert_eq!(block_reward(0), 0);
        assert_eq!(block_reward(1), 50);
        assert_eq!(block_reward(HALVING_EVERY), 50);
        assert_eq!(block_reward(HALVING_EVERY + 1), 25);
    }

    /// Mine 100 blocks. Each pass checks linkage, subsidy, signature target and balance.
    #[test]
    fn bug_loop_one_hundred_blocks() {
        let id = Identity::from_master(&[9u8; 32]);
        let other = Identity::from_master(&[3u8; 32]);
        let mut chain = LocalChain::from_genesis();
        let mut bugs = Vec::new();
        for n in 1..=100u64 {
            let time = GENESIS_TIME + n;
            let block = match chain.mine_on_tip(&id.master_bytes(), 4, time) {
                Ok(block) => block,
                Err(e) => {
                    bugs.push(format!("mine {n}: {e}"));
                    break;
                }
            };
            let once = onetime_identity(&id.master_bytes(), n);
            if block.header.miner_ed != once.public_hex() {
                bugs.push(format!("payee {n}"));
            }
            if block.header.miner_ed == id.public_hex()
                || block.header.miner_pq == id.pq_public_hex()
            {
                bugs.push(format!("long-term key written on block {n}"));
            }
            if block.coinbase.value != block_reward(n) {
                bugs.push(format!("subsidy {n}: {}", block.coinbase.value));
            }
            if block.header.pq_sig.len() < 64 || block.header.sig.is_empty() {
                bugs.push(format!("missing hybrid signature at {n}"));
            }
            let mut bare = block.clone();
            bare.header.pq_sig.clear();
            if bare.validate().is_ok() {
                bugs.push(format!("block accepted without ML-DSA at {n}"));
            }
            let mut stolen = block.clone();
            stolen.coinbase.value = stolen.coinbase.value.saturating_add(1);
            if chain.append(stolen).is_ok() {
                bugs.push(format!("inflated subsidy accepted at {n}"));
            }
            if let Err(e) = chain.append(block) {
                bugs.push(format!("append {n}: {e}"));
                break;
            }
            if chain.height != n || chain.blocks.len() != n as usize + 1 {
                bugs.push(format!("height {n}"));
            }
            if chain.blocks[n as usize].header.prev != chain.blocks[n as usize - 1].header.hash() {
                bugs.push(format!("link {n}"));
            }
            if validate_spend_ref(&chain.genesis_hash).is_ok() {
                bugs.push(format!("genesis became spendable at {n}"));
            }
        }
        assert!(bugs.is_empty(), "{bugs:?}");
        let seen: std::collections::HashSet<_> = chain
            .blocks
            .iter()
            .skip(1)
            .map(|block| block.header.miner_ed.clone())
            .collect();
        assert_eq!(seen.len(), 100, "one-time keys must not repeat");
        assert_eq!(chain.balance_of_master(&id.master_bytes()), 50 * 100);
        assert_eq!(chain.balance_of_master(&other.master_bytes()), 0);
    }
}
