//! Commit-reveal seeds and deterministic, unbiased randomness
//! (`docs/FAIRNESS.md` §2–§6). This is the only module that uses cryptography.

use core::fmt;
use core::num::NonZeroU8;
use core::str::FromStr;

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::error::{ClientSeedError, EntropyError, HexError};

type HmacSha256 = Hmac<Sha256>;

/// Length in bytes of a server seed, a commitment and an HMAC-SHA256 block.
const LEN: usize = 32;

/// The server's secret seed for one game.
///
/// The server creates it, shows its [`Commitment`] to the player, and reveals
/// it in the record of the finished game. To make misuse hard, a `ServerSeed`
/// cannot be cloned or copied, has no accessor for its bytes, and its `Debug`
/// output shows only the commitment. Playing a game and revealing both take
/// it by value, so one `ServerSeed` value serves exactly one game, or is
/// revealed unused. The type cannot track copies of its bytes: a caller that
/// uses [`from_secret_bytes`](Self::from_secret_bytes) must keep them
/// single-use itself.
///
/// ```compile_fail,E0599
/// use honoroll_games::ServerSeed;
/// let seed = ServerSeed::from_secret_bytes([7; 32]);
/// let copy = seed.clone(); // a seed is used for exactly one game
/// ```
///
/// ```compile_fail,E0616
/// use honoroll_games::ServerSeed;
/// let seed = ServerSeed::from_secret_bytes([7; 32]);
/// let bytes = seed.bytes; // the secret bytes are not readable
/// ```
///
/// ```compile_fail,E0382
/// use honoroll_games::ServerSeed;
/// let seed = ServerSeed::from_secret_bytes([7; 32]);
/// let revealed = seed.reveal();
/// let commitment = seed.commitment(); // a revealed seed cannot be used again
/// ```
pub struct ServerSeed {
    bytes: [u8; LEN],
    commitment: Commitment,
}

impl ServerSeed {
    /// A fresh seed from the operating system's cryptographically secure RNG.
    ///
    /// # Errors
    ///
    /// [`EntropyError`] if the operating system's RNG fails.
    pub fn generate() -> Result<Self, EntropyError> {
        let mut bytes = [0; LEN];
        getrandom::fill(&mut bytes).map_err(EntropyError)?;
        Ok(Self::from_secret_bytes(bytes))
    }

    /// A seed from bytes the caller already holds.
    ///
    /// For a service that draws the bytes from its own CSPRNG and keeps them
    /// (encrypted) so it can recover open games, and for tests. The bytes MUST
    /// come from a CSPRNG, MUST NOT be used for more than one game, and MUST
    /// NOT be bytes that have already been revealed.
    #[must_use]
    pub fn from_secret_bytes(bytes: [u8; LEN]) -> Self {
        Self {
            commitment: Commitment::of(&bytes),
            bytes,
        }
    }

    /// The commitment to show the player before they choose a client seed.
    #[must_use]
    pub fn commitment(&self) -> Commitment {
        self.commitment
    }

    /// What [`RevealedSeed::draw`] will give once this seed is revealed: for
    /// a game that draws while it is being played (HiLo). Crate-internal, so
    /// the outcomes of a seed cannot be computed before it is revealed.
    pub(crate) fn draw(&self, game: Game, client_seed: &ClientSeed, step: u32, n: NonZeroU8) -> u8 {
        uniform_below(
            &mut ByteStream::new(&self.bytes, game, client_seed, step),
            n,
        )
    }

    /// Reveals the seed. The games call this when they finish; a service can
    /// also call it to retire a commitment that was never used. It consumes
    /// the seed, so this value can no longer be used for a game.
    #[must_use]
    pub fn reveal(self) -> RevealedSeed {
        RevealedSeed(self.bytes)
    }
}

impl fmt::Debug for ServerSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerSeed")
            .field("commitment", &self.commitment)
            .finish_non_exhaustive()
    }
}

/// A server seed after its game has finished: public data, part of the record.
///
/// Outcomes can only be derived from a revealed seed, so anyone holding a
/// record can recompute them. Written as 64 lowercase hex characters.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RevealedSeed([u8; LEN]);

impl RevealedSeed {
    /// A revealed seed from its raw bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; LEN]) -> Self {
        Self(bytes)
    }

    /// The raw seed bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; LEN] {
        &self.0
    }

    /// The commitment to this seed, `SHA-256` of the raw bytes.
    #[must_use]
    pub fn commitment(&self) -> Commitment {
        Commitment::of(&self.0)
    }

    /// The uniform integer in `[0, n)` that `game` draws at `step`
    /// (`docs/FAIRNESS.md` §5 and §6).
    #[must_use]
    pub fn draw(&self, game: Game, client_seed: &ClientSeed, step: u32, n: NonZeroU8) -> u8 {
        uniform_below(&mut ByteStream::new(&self.0, game, client_seed, step), n)
    }
}

impl fmt::Display for RevealedSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(f, &self.0)
    }
}

impl fmt::Debug for RevealedSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RevealedSeed({self})")
    }
}

impl FromStr for RevealedSeed {
    type Err = HexError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_hex(s).map(Self)
    }
}

/// `SHA-256` of a server seed's 32 raw bytes. Written as 64 lowercase hex
/// characters.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Commitment([u8; LEN]);

impl Commitment {
    fn of(seed: &[u8; LEN]) -> Self {
        Self(Sha256::digest(seed).into())
    }

    /// The raw digest bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; LEN] {
        &self.0
    }
}

impl fmt::Display for Commitment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(f, &self.0)
    }
}

impl fmt::Debug for Commitment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Commitment({self})")
    }
}

impl FromStr for Commitment {
    type Err = HexError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_hex(s).map(Self)
    }
}

/// The player's seed: 1 to 64 characters from `A-Z`, `a-z`, `0-9`, `_` and
/// `-` (`docs/FAIRNESS.md` §3).
///
/// The player's client should pick a fresh random one for every game, after
/// it has seen the server's commitment. No valid client seed contains `:`, so
/// the HMAC message that embeds it is unambiguous.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct ClientSeed(String);

impl ClientSeed {
    /// The maximum length, in characters.
    pub const MAX_LEN: usize = 64;

    /// Validates a client seed.
    ///
    /// # Errors
    ///
    /// [`ClientSeedError`] if `value` is empty, too long or has a character
    /// outside the allowed set.
    pub fn new(value: impl Into<String>) -> Result<Self, ClientSeedError> {
        let value = value.into();
        if value.is_empty() {
            return Err(ClientSeedError::Empty);
        }
        if !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(ClientSeedError::InvalidCharacter);
        }
        // Only ASCII is left, so bytes and characters are the same.
        if value.len() > Self::MAX_LEN {
            return Err(ClientSeedError::TooLong(value.len()));
        }
        Ok(Self(value))
    }

    /// The client seed as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ClientSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ClientSeed {
    type Err = ClientSeedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for ClientSeed {
    type Error = ClientSeedError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// The game a random draw is for. Its tag goes into every HMAC message, so
/// the games never share random bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Game {
    /// Coinflip, tag `coinflip`.
    Coinflip,
    /// HiLo, tag `hilo`.
    Hilo,
}

impl Game {
    /// The tag used in the HMAC message.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Coinflip => "coinflip",
            Self::Hilo => "hilo",
        }
    }
}

/// `game ":" client_seed ":" dec(step) ":" dec(counter)` (`docs/FAIRNESS.md` §5).
fn message(game: Game, client_seed: &ClientSeed, step: u32, counter: u32) -> String {
    format!("{}:{}:{step}:{counter}", game.tag(), client_seed.as_str())
}

/// `block(game, step, counter) = HMAC-SHA256(key = seed, msg = message(...))`.
fn block(
    seed: &[u8; LEN],
    game: Game,
    client_seed: &ClientSeed,
    step: u32,
    counter: u32,
) -> [u8; LEN] {
    // HMAC zero-pads keys shorter than the hash's 64-byte block (RFC 2104), so
    // the seed padded to 64 bytes is the same key. The fixed-size constructor
    // avoids handling a length error that cannot happen.
    let mut key = [0; 64];
    key[..LEN].copy_from_slice(seed);
    let mut mac = HmacSha256::new(&key.into());
    mac.update(message(game, client_seed, step, counter).as_bytes());
    mac.finalize().into_bytes().into()
}

/// A source of bytes for [`uniform_below`]. Lets the tests feed it chosen
/// bytes to reach the rejection path, which real streams almost never take.
trait ByteSource {
    fn next_byte(&mut self) -> u8;
}

/// The byte stream of one step: `block(.., 0) ‖ block(.., 1) ‖ …`, consumed in
/// order. A block is computed only when the previous one is used up.
struct ByteStream<'a> {
    seed: &'a [u8; LEN],
    game: Game,
    client_seed: &'a ClientSeed,
    step: u32,
    next_counter: u32,
    block: [u8; LEN],
    position: usize,
}

impl<'a> ByteStream<'a> {
    fn new(seed: &'a [u8; LEN], game: Game, client_seed: &'a ClientSeed, step: u32) -> Self {
        Self {
            seed,
            game,
            client_seed,
            step,
            next_counter: 0,
            block: [0; LEN],
            position: LEN,
        }
    }
}

impl ByteSource for ByteStream<'_> {
    fn next_byte(&mut self) -> u8 {
        if self.position == LEN {
            self.block = block(
                self.seed,
                self.game,
                self.client_seed,
                self.step,
                self.next_counter,
            );
            // A new block is needed only when all 32 bytes of the previous one
            // are rejected: at most (127/256)^32 < 2e-10 per block (n = 129,
            // the worst case), so 2^32 blocks are never reached; wrapping
            // keeps this free of a panic path.
            self.next_counter = self.next_counter.wrapping_add(1);
            self.position = 0;
        }
        let byte = self.block[self.position];
        self.position += 1;
        byte
    }
}

/// A uniform integer in `[0, n)`, by rejection sampling on bytes
/// (`docs/FAIRNESS.md` §6).
///
/// `threshold` is the largest multiple of `n` not above 256, so the accepted
/// bytes `[0, threshold)` map onto every value in `[0, n)` exactly
/// `threshold / n` times.
fn uniform_below(source: &mut impl ByteSource, n: NonZeroU8) -> u8 {
    let n = n.get();
    let threshold = 256 - 256 % u16::from(n);
    loop {
        let byte = source.next_byte();
        if u16::from(byte) < threshold {
            return byte % n;
        }
    }
}

/// Commitments and revealed seeds serialize as 64 lowercase hex characters,
/// client seeds as their string; all three are validated when deserialized.
#[cfg(feature = "serde")]
mod serde_impls {
    use core::fmt::Display;
    use core::str::FromStr;

    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{ClientSeed, Commitment, RevealedSeed};

    fn parse<'de, D, T>(deserializer: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: FromStr<Err: Display>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }

    macro_rules! as_validated_string {
        ($($type:ty),*) => {$(
            impl Serialize for $type {
                fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                    serializer.collect_str(self)
                }
            }

            impl<'de> Deserialize<'de> for $type {
                fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                    parse(deserializer)
                }
            }
        )*};
    }

    as_validated_string!(ClientSeed, Commitment, RevealedSeed);
}

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8; LEN]) -> fmt::Result {
    bytes.iter().try_for_each(|b| write!(f, "{b:02x}"))
}

/// Parses exactly 64 lowercase hex characters, the only accepted encoding.
fn parse_hex(s: &str) -> Result<[u8; LEN], HexError> {
    if s.len() != 2 * LEN {
        // Report characters, not bytes: they differ for non-ASCII input.
        return Err(HexError::Length(s.chars().count()));
    }
    let mut bytes = [0; LEN];
    for (byte, pair) in bytes.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        *byte = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Ok(bytes)
}

fn hex_digit(c: u8) -> Result<u8, HexError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(HexError::InvalidDigit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE_SEED_HEX: &str =
        "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const EXAMPLE_COMMITMENT_HEX: &str =
        "630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd";

    fn example_bytes() -> [u8; LEN] {
        core::array::from_fn(|i| u8::try_from(i).unwrap())
    }

    fn client(s: &str) -> ClientSeed {
        ClientSeed::new(s).unwrap()
    }

    fn nz(n: u8) -> NonZeroU8 {
        NonZeroU8::new(n).unwrap()
    }

    /// Bytes chosen by the test, then zeros.
    struct Bytes(Vec<u8>, usize);

    impl ByteSource for Bytes {
        fn next_byte(&mut self) -> u8 {
            let byte = self.0.get(self.1).copied().unwrap_or(0);
            self.1 += 1;
            byte
        }
    }

    #[test]
    fn commitment_matches_spec_example() {
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        assert_eq!(seed.commitment().to_string(), EXAMPLE_COMMITMENT_HEX);
        let revealed = RevealedSeed::from_bytes(example_bytes());
        assert_eq!(revealed.to_string(), EXAMPLE_SEED_HEX);
        assert_eq!(revealed.commitment(), seed.commitment());
    }

    #[test]
    fn server_seed_debug_shows_only_the_commitment() {
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        let debug = format!("{seed:?}");
        assert!(debug.contains(EXAMPLE_COMMITMENT_HEX), "{debug}");
        assert!(!debug.contains(EXAMPLE_SEED_HEX), "{debug}");
        assert!(!debug.contains("[0, 1, 2"), "{debug}");
    }

    #[test]
    fn reveal_returns_the_committed_bytes() {
        let seed = ServerSeed::from_secret_bytes(example_bytes());
        let commitment = seed.commitment();
        let revealed = seed.reveal();
        assert_eq!(revealed.as_bytes(), &example_bytes());
        assert_eq!(revealed.commitment(), commitment);
    }

    #[test]
    fn generated_seeds_are_fresh_and_committed() {
        let a = ServerSeed::generate().unwrap();
        let b = ServerSeed::generate().unwrap();
        assert_ne!(a.commitment(), b.commitment());
        let commitment = a.commitment();
        assert_eq!(a.reveal().commitment(), commitment);
    }

    #[test]
    fn hex_round_trips_and_is_strict() {
        let seed: RevealedSeed = EXAMPLE_SEED_HEX.parse().unwrap();
        assert_eq!(seed.as_bytes(), &example_bytes());
        let commitment: Commitment = EXAMPLE_COMMITMENT_HEX.parse().unwrap();
        assert_eq!(commitment.to_string(), EXAMPLE_COMMITMENT_HEX);
        assert_eq!(commitment, seed.commitment());

        let upper = EXAMPLE_SEED_HEX.to_uppercase();
        assert_eq!(upper.parse::<RevealedSeed>(), Err(HexError::InvalidDigit));
        let short = &EXAMPLE_SEED_HEX[1..];
        assert_eq!(short.parse::<RevealedSeed>(), Err(HexError::Length(63)));
        let long = format!("{EXAMPLE_SEED_HEX}0");
        assert_eq!(long.parse::<Commitment>(), Err(HexError::Length(65)));
        let prefixed = format!("0x{}", &EXAMPLE_SEED_HEX[2..]);
        assert_eq!(
            prefixed.parse::<RevealedSeed>(),
            Err(HexError::InvalidDigit)
        );
        let non_hex = format!("g{}", &EXAMPLE_SEED_HEX[1..]);
        assert_eq!(non_hex.parse::<Commitment>(), Err(HexError::InvalidDigit));
        // 64 bytes, but not 64 characters.
        let multibyte = format!("é{}", &EXAMPLE_SEED_HEX[2..]);
        assert_eq!(
            multibyte.parse::<RevealedSeed>(),
            Err(HexError::InvalidDigit)
        );
        // 62 bytes in 31 characters: the length is counted in characters.
        let accents = "é".repeat(31);
        assert_eq!(accents.parse::<Commitment>(), Err(HexError::Length(31)));
    }

    #[test]
    fn client_seed_charset_is_exactly_the_spec_one() {
        for byte in 0..=u8::MAX {
            let c = char::from(byte);
            let allowed = c.is_ascii_alphanumeric() || c == '_' || c == '-';
            let parsed = ClientSeed::new(c.to_string());
            assert_eq!(parsed.is_ok(), allowed, "{byte:#04x}");
            if !allowed {
                assert_eq!(parsed, Err(ClientSeedError::InvalidCharacter));
            }
        }
    }

    #[test]
    fn client_seed_length_bounds() {
        assert_eq!(ClientSeed::new(""), Err(ClientSeedError::Empty));
        assert!(ClientSeed::new("a").is_ok());
        assert!(ClientSeed::new("a".repeat(64)).is_ok());
        assert_eq!(
            ClientSeed::new("a".repeat(65)),
            Err(ClientSeedError::TooLong(65))
        );
        assert_eq!(
            ClientSeed::new("player:seed"),
            Err(ClientSeedError::InvalidCharacter)
        );
        assert_eq!(
            ClientSeed::new("player-seed\n"),
            Err(ClientSeedError::InvalidCharacter)
        );
        assert_eq!(client("player-seed").to_string(), "player-seed");
    }

    #[test]
    fn message_format() {
        let seed = client("player-seed");
        assert_eq!(
            message(Game::Coinflip, &seed, 0, 0),
            "coinflip:player-seed:0:0"
        );
        assert_eq!(message(Game::Hilo, &seed, 12, 3), "hilo:player-seed:12:3");
        assert_eq!(
            message(Game::Coinflip, &client("a"), 10, u32::MAX),
            "coinflip:a:10:4294967295"
        );
    }

    #[test]
    fn uniform_below_is_exact_for_every_n_and_byte() {
        for n in 1..=u8::MAX {
            let threshold = 256 - 256 % u16::from(n);
            let mut hits = vec![0_u16; usize::from(n)];
            for byte in 0..=u8::MAX {
                // The byte, then a 0 that is always accepted.
                let mut source = Bytes(vec![byte], 0);
                let value = uniform_below(&mut source, nz(n));
                if u16::from(byte) < threshold {
                    assert_eq!((value, source.1), (byte % n, 1), "n={n} byte={byte}");
                    hits[usize::from(value)] += 1;
                } else {
                    assert_eq!((value, source.1), (0, 2), "n={n} byte={byte} is rejected");
                }
            }
            // Every value is produced by exactly threshold / n bytes.
            assert!(hits.iter().all(|&h| h == threshold / u16::from(n)), "n={n}");
        }
    }

    #[test]
    fn byte_stream_moves_to_the_next_block_after_32_bytes() {
        let seed = example_bytes();
        let client_seed = client("player-seed");
        let mut stream = ByteStream::new(&seed, Game::Hilo, &client_seed, 7);
        let first: Vec<u8> = (0..LEN).map(|_| stream.next_byte()).collect();
        assert_eq!(first, block(&seed, Game::Hilo, &client_seed, 7, 0));
        let next = block(&seed, Game::Hilo, &client_seed, 7, 1);
        assert_eq!(stream.next_byte(), next[0]);
        assert_eq!(stream.next_byte(), next[1]);
    }

    #[test]
    fn draw_matches_spec_coinflip_example() {
        // First byte of block("coinflip", 0, 0) is 0x18: even, so heads (0).
        let revealed = RevealedSeed::from_bytes(example_bytes());
        let first = block(
            revealed.as_bytes(),
            Game::Coinflip,
            &client("player-seed"),
            0,
            0,
        )[0];
        assert_eq!(first, 0x18);
        assert_eq!(
            revealed.draw(Game::Coinflip, &client("player-seed"), 0, nz(2)),
            0
        );
    }

    #[test]
    fn games_do_not_share_bytes() {
        let seed = example_bytes();
        let client_seed = client("player-seed");
        assert_ne!(
            block(&seed, Game::Coinflip, &client_seed, 0, 0),
            block(&seed, Game::Hilo, &client_seed, 0, 0)
        );
    }

    /// Known answers from the independent reference implementation.
    mod vectors {
        use super::*;
        use serde_json::Value;

        fn vectors() -> Value {
            serde_json::from_str(include_str!("../tests/vectors/v1.json")).unwrap()
        }

        fn str_field<'a>(case: &'a Value, key: &str) -> &'a str {
            case[key].as_str().unwrap()
        }

        fn u32_field(case: &Value, key: &str) -> u32 {
            u32::try_from(case[key].as_u64().unwrap()).unwrap()
        }

        #[test]
        fn commitments() {
            let cases = vectors()["commitments"].as_array().unwrap().clone();
            assert!(!cases.is_empty());
            for case in &cases {
                let seed: RevealedSeed = str_field(case, "server_seed").parse().unwrap();
                assert_eq!(seed.commitment().to_string(), str_field(case, "commitment"));
                let server_seed = ServerSeed::from_secret_bytes(*seed.as_bytes());
                assert_eq!(server_seed.commitment(), seed.commitment());
            }
        }

        #[test]
        fn hmac_blocks() {
            let cases = vectors()["hmac_blocks"].as_array().unwrap().clone();
            assert!(!cases.is_empty());
            for case in &cases {
                let seed: RevealedSeed = str_field(case, "server_seed").parse().unwrap();
                let game = match str_field(case, "game") {
                    "coinflip" => Game::Coinflip,
                    "hilo" => Game::Hilo,
                    other => panic!("unknown game {other}"),
                };
                let client_seed = client(str_field(case, "client_seed"));
                let (step, counter) = (u32_field(case, "step"), u32_field(case, "counter"));
                assert_eq!(
                    message(game, &client_seed, step, counter),
                    str_field(case, "message")
                );
                let block = block(seed.as_bytes(), game, &client_seed, step, counter);
                let expected: RevealedSeed = str_field(case, "block").parse().unwrap();
                assert_eq!(&block, expected.as_bytes());
            }
        }
    }
}
