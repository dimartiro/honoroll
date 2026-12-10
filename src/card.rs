//! Playing cards (`docs/FAIRNESS.md` §9.1).
//!
//! HiLo draws every card independently from all 52 cards, with replacement,
//! and compares cards by rank only: the suit is shown, never compared. So
//! [`Rank`] is ordered, aces low, and [`Suit`] and [`Card`] are not.

use core::fmt;
use core::str::FromStr;

use crate::error::CardError;

/// The rank letters of §9.1, ace first.
const RANK_LETTERS: &[u8; 13] = b"A23456789TJQK";
/// The suit letters of §9.1, in draw order.
const SUIT_LETTERS: &[u8; 4] = b"CDHS";

/// A rank, ordered from the ace (low) to the king.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Rank {
    /// Ace, value 1: the lowest rank.
    Ace = 1,
    /// Two.
    Two,
    /// Three.
    Three,
    /// Four.
    Four,
    /// Five.
    Five,
    /// Six.
    Six,
    /// Seven.
    Seven,
    /// Eight.
    Eight,
    /// Nine.
    Nine,
    /// Ten, written `T`.
    Ten,
    /// Jack, value 11.
    Jack,
    /// Queen, value 12.
    Queen,
    /// King, value 13: the highest rank.
    King,
}

impl Rank {
    /// Every rank, from the ace to the king.
    pub const ALL: [Self; 13] = [
        Self::Ace,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Five,
        Self::Six,
        Self::Seven,
        Self::Eight,
        Self::Nine,
        Self::Ten,
        Self::Jack,
        Self::Queen,
        Self::King,
    ];

    /// The rank's value: 1 for the ace up to 13 for the king.
    #[must_use]
    pub const fn value(self) -> u8 {
        self as u8
    }

    /// The rank's letter in a card's text form: one of `A23456789TJQK`.
    #[must_use]
    pub fn letter(self) -> char {
        char::from(RANK_LETTERS[usize::from(self.value() - 1)])
    }
}

/// A suit, in the order cards are numbered (§9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Suit {
    /// Clubs, written `C`.
    Clubs,
    /// Diamonds, written `D`.
    Diamonds,
    /// Hearts, written `H`.
    Hearts,
    /// Spades, written `S`.
    Spades,
}

impl Suit {
    /// Every suit, in the order cards are numbered.
    pub const ALL: [Self; 4] = [Self::Clubs, Self::Diamonds, Self::Hearts, Self::Spades];

    /// The suit's letter in a card's text form: one of `CDHS`.
    #[must_use]
    pub fn letter(self) -> char {
        char::from(SUIT_LETTERS[usize::from(self as u8)])
    }
}

/// A playing card.
///
/// It is written as its rank letter followed by its suit letter: `QH` is the
/// queen of hearts, `TC` the ten of clubs. [`Display`](fmt::Display) and
/// [`FromStr`] use that form, and so does serde, with the `serde` feature.
///
/// ```
/// use honoroll_games::{Card, Rank, Suit};
///
/// let card: Card = "QH".parse()?;
/// assert_eq!(card, Card { rank: Rank::Queen, suit: Suit::Hearts });
/// assert_eq!(card.to_string(), "QH");
/// assert!("10H".parse::<Card>().is_err());
/// # Ok::<(), honoroll_games::CardError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Card {
    /// The rank, which is what HiLo compares.
    pub rank: Rank,
    /// The suit, which is only shown.
    pub suit: Suit,
}

impl Card {
    /// Card number `i` of §9.1, for `i` below 52: rank `(i mod 13) + 1` and
    /// suit `"CDHS"[i div 13]`. `None` from 52 up.
    ///
    /// ```
    /// use honoroll_games::Card;
    ///
    /// assert_eq!(Card::from_index(13).map(|c| c.to_string()).as_deref(), Some("AD"));
    /// assert_eq!(Card::from_index(52), None);
    /// ```
    #[must_use]
    pub fn from_index(i: u8) -> Option<Self> {
        Some(Self {
            rank: *Rank::ALL.get(usize::from(i % 13))?,
            suit: *Suit::ALL.get(usize::from(i / 13))?,
        })
    }
}

impl fmt::Display for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.rank.letter(), self.suit.letter())
    }
}

impl FromStr for Card {
    type Err = CardError;

    /// Exactly two characters: a rank letter from `A23456789TJQK`, then a suit
    /// letter from `CDHS`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let [rank, suit] = s.as_bytes() else {
            return Err(CardError);
        };
        let rank = RANK_LETTERS.iter().position(|c| c == rank);
        let suit = SUIT_LETTERS.iter().position(|c| c == suit);
        match (rank, suit) {
            (Some(rank), Some(suit)) => Ok(Self {
                rank: *Rank::ALL.get(rank).ok_or(CardError)?,
                suit: *Suit::ALL.get(suit).ok_or(CardError)?,
            }),
            _ => Err(CardError),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Card {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// Only the string form.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Card {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let card = String::deserialize(deserializer)?;
        card.parse().map_err(|_| {
            serde::de::Error::invalid_value(
                serde::de::Unexpected::Str(&card),
                &"a card such as \"QH\"",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_cards() -> impl Iterator<Item = Card> {
        (0..=u8::MAX).filter_map(Card::from_index)
    }

    #[test]
    fn ranks_count_from_the_ace() {
        let values: Vec<u8> = Rank::ALL.iter().map(|r| r.value()).collect();
        assert_eq!(values, (1..=13).collect::<Vec<u8>>());
        let letters: String = Rank::ALL.iter().map(|r| r.letter()).collect();
        assert_eq!(letters, "A23456789TJQK");
        // Ordered by value: aces are low.
        assert!(Rank::ALL.is_sorted());
        assert!(Rank::Ace < Rank::Two && Rank::Queen < Rank::King);
    }

    #[test]
    fn suits_are_numbered_clubs_diamonds_hearts_spades() {
        let letters: String = Suit::ALL.iter().map(|s| s.letter()).collect();
        assert_eq!(letters, "CDHS");
    }

    #[test]
    fn index_follows_the_spec() {
        let written: Vec<String> = all_cards().map(|c| c.to_string()).collect();
        assert_eq!(written.len(), 52);
        assert_eq!(
            written.join(" "),
            "AC 2C 3C 4C 5C 6C 7C 8C 9C TC JC QC KC \
             AD 2D 3D 4D 5D 6D 7D 8D 9D TD JD QD KD \
             AH 2H 3H 4H 5H 6H 7H 8H 9H TH JH QH KH \
             AS 2S 3S 4S 5S 6S 7S 8S 9S TS JS QS KS"
        );
        // The §9.1 example: 65 mod 52 = 13 is the ace of diamonds.
        assert_eq!(
            Card::from_index(13),
            Some(Card {
                rank: Rank::Ace,
                suit: Suit::Diamonds
            })
        );
        assert_eq!(Card::from_index(52), None);
        assert_eq!(Card::from_index(u8::MAX), None);
    }

    #[test]
    fn text_form_round_trips() {
        for card in all_cards() {
            assert_eq!(card.to_string().parse(), Ok(card));
        }
        assert_eq!(
            "TC".parse(),
            Ok(Card {
                rank: Rank::Ten,
                suit: Suit::Clubs
            })
        );
    }

    #[test]
    fn text_form_is_strict() {
        for bad in [
            "", "A", "ADD", "ad", "Ad", "aD", "10D", "1D", "0D", "AX", "XD", " AD", "AD ", "A D",
            "é", "Aé", "🂡",
        ] {
            assert_eq!(bad.parse::<Card>(), Err(CardError), "{bad:?}");
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_uses_the_text_form() {
        let card = Card {
            rank: Rank::Queen,
            suit: Suit::Hearts,
        };
        assert_eq!(serde_json::to_string(&card).unwrap(), r#""QH""#);
        assert_eq!(serde_json::from_str::<Card>(r#""QH""#).unwrap(), card);
        let cards: Vec<Card> = serde_json::from_str(r#"["AD", "KD", "QH"]"#).unwrap();
        assert_eq!(cards.len(), 3);
        for bad in [
            r#""qh""#,
            r#""10H""#,
            "12",
            "null",
            r#"["Q", "H"]"#,
            r#"{"rank": "Q", "suit": "H"}"#,
        ] {
            assert!(serde_json::from_str::<Card>(bad).is_err(), "{bad}");
        }
    }
}
