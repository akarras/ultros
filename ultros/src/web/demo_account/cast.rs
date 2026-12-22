//! Who the demo account belongs to and what is on its shelves. Everyone here
//! is made up. Items are named rather than numbered so a reader can tell what
//! a screenshot should show; a test checks every name against the game data.

/// Synthetic Discord ids, clear of the ones the browser suites log in with.
pub(super) const OWNER: i64 = 912_741_005_137_620_100;
pub(super) const OWNER_NAME: &str = "Wren";
pub(super) const MIKA: i64 = OWNER + 1;
pub(super) const ORSA: i64 = OWNER + 2;
pub(super) const TOBIN: i64 = OWNER + 3;
/// Everyone else in the free company, numbered from here.
pub(super) const COMPANY: i64 = OWNER + 10;

pub(super) const FRIENDS: [(i64, &str); 3] = [(MIKA, "Mika"), (ORSA, "Orsa"), (TOBIN, "Tobin")];

pub(super) const COMPANY_NAMES: [&str; 14] = [
    "Ashe",
    "Bramble",
    "Cole",
    "Dunstan",
    "Elowen",
    "Fitch",
    "Greer",
    "Hollis",
    "Isolde",
    "Jory",
    "Kestrel",
    "Lark of the Lower La Noscean Lighthouse",
    "Merrin",
    "Nell",
];

/// Discord guild ids for the mirrored group and the one that lost its bot.
pub(super) const COMPANY_GUILD: i64 = OWNER + 100;
pub(super) const FROZEN_GUILD: i64 = OWNER + 101;

/// How our price compares with the cheapest one somebody else is asking.
#[derive(Clone, Copy)]
pub(super) enum Stance {
    /// Cheapest by this many percent.
    Under(i32),
    Tied,
    /// Undercut by this many percent.
    Over(i32),
}
use Stance::*;

#[derive(Clone, Copy)]
pub(super) struct Stock {
    pub item: &'static str,
    pub hq: bool,
    pub quantity: i32,
    /// Used when the market has nobody else selling the item.
    pub price: i32,
    pub stance: Stance,
}

const fn nq(item: &'static str, quantity: i32, price: i32, stance: Stance) -> Stock {
    Stock {
        item,
        hq: false,
        quantity,
        price,
        stance,
    }
}

const fn hq(item: &'static str, quantity: i32, price: i32, stance: Stance) -> Stock {
    Stock {
        hq: true,
        ..nq(item, quantity, price, stance)
    }
}

pub(super) struct Shop {
    pub name: &'static str,
    pub gil: i64,
    pub stock: &'static [Stock],
}

pub(super) struct Person {
    pub name: (&'static str, &'static str),
    /// The first lives on the home world, the second on a neighbour.
    pub away: bool,
    pub pocket: i64,
    pub shops: &'static [Shop],
}

pub(super) const PEOPLE: [Person; 2] = [
    Person {
        name: ("Wren", "Ashdown"),
        away: false,
        pocket: 21_480_300,
        shops: &[
            Shop {
                name: "Thimblewick",
                gil: 6_204_118,
                stock: &[
                    nq("Iron Ingot", 99, 180, Over(38)),
                    hq("Iron Ingot", 24, 240, Under(4)),
                    nq("Cobalt Ingot", 99, 410, Under(2)),
                    nq("Darksteel Ingot", 60, 890, Over(6)),
                    nq("Undyed Cotton Cloth", 99, 120, Tied),
                    nq("Boar Leather", 40, 260, Under(9)),
                    nq("Mahogany Lumber", 99, 540, Over(21)),
                    nq("Silk Thread", 99, 75, Under(1)),
                    nq("Growth Formula Alpha", 99, 95, Over(12)),
                    nq("Levinchrome Aethersand", 30, 900, Under(3)),
                    nq("Ra'Kaznar Ingot", 20, 3_900, Over(4)),
                    hq("Claro Walnut Lumber", 12, 6_200, Under(5)),
                ],
            },
            Shop {
                name: "Saltmarsh",
                gil: 3_918_540,
                stock: &[
                    hq("Moqueca", 60, 780, Over(9)),
                    hq("Pineapple Orange Jelly", 30, 560, Under(3)),
                    hq("Baked Eggplant", 30, 410, Tied),
                    hq("Caramel Popcorn", 99, 640, Over(2)),
                    hq("Mate Cookie", 99, 520, Under(6)),
                    hq("Creamy Alpaca Pasta", 60, 350, Under(2)),
                    hq("Grade 3 Gemdraught of Dexterity", 20, 1_900, Over(17)),
                    hq("Grade 4 Gemdraught of Dexterity", 40, 3_400, Under(1)),
                    nq("Potash", 99, 65, Over(55)),
                ],
            },
            Shop {
                name: "Quillfeather",
                gil: 11_760_002,
                stock: &[
                    nq("Glade Chandelier", 1, 42_000, Under(8)),
                    nq("Glade Canopy Bed", 1, 65_000, Over(11)),
                    nq("Glade Blossom Rug", 1, 18_500, Tied),
                    nq("Glade Bookshelf", 1, 24_000, Under(2)),
                    nq("Moogle Letter Box", 1, 88_000, Over(26)),
                    nq("Wind-up Airship", 1, 140_000, Under(4)),
                    nq("General-purpose Jet Black Dye", 5, 410_000, Over(1)),
                    nq("General-purpose Pure White Dye", 3, 385_000, Under(1)),
                    nq("Glade Cottage Permit (Wood)", 1, 510_000, Over(8)),
                ],
            },
            Shop {
                name: "Ollieander",
                gil: 1_045_771,
                stock: &[
                    hq("Courtly Lover's Hairpin of Aiming", 1, 290_000, Over(14)),
                    nq("Savage Might Materia XII", 10, 9_800, Under(2)),
                    nq("Heavens' Eye Materia XII", 10, 7_400, Over(5)),
                    nq("Grade 3 Wheel of Pilgrimage", 3, 229_000, Tied),
                    hq("Claro Walnut Fishing Rod", 1, 120_000, Under(7)),
                    hq("Thavnairian Bustier", 1, 31_000, Over(33)),
                ],
            },
        ],
    },
    Person {
        name: ("Pell", "Marrow"),
        away: true,
        pocket: 2_310_950,
        shops: &[
            Shop {
                name: "Brasslantern",
                gil: 884_200,
                stock: &[
                    nq("Mythrite Ingot", 99, 310, Under(5)),
                    nq("Darksteel Ingot", 99, 870, Over(3)),
                    nq("Gomphotherium Leather", 20, 2_700, Under(2)),
                    nq("Ice Cluster", 999, 40, Over(18)),
                    nq("Fire Cluster", 999, 45, Under(6)),
                ],
            },
            Shop {
                name: "Dustmote",
                gil: 0,
                stock: &[],
            },
        ],
    },
];

/// A retainer added by hand, with no character attached yet.
pub(super) const UNASSIGNED: Shop = Shop {
    name: "Fogbottom",
    gil: 0,
    stock: &[
        nq("Iron Ingot", 50, 180, Over(61)),
        nq("Elm Lumber", 99, 130, Under(3)),
    ],
};

/// In the game but not on Universalis yet: only the plug-in has seen it.
pub(super) const PRIVATE_SHOP: &str = "Dustmote";
pub(super) const PRIVATE_STOCK: [(&str, bool, i32, i64); 3] = [
    ("Cobalt Ingot", false, 60, 455),
    ("Caramel Popcorn", true, 40, 610),
    ("Glade Bookshelf", false, 1, 22_500),
];

/// Sellers to compete with when the local market has none for an item.
pub(super) const RIVALS: [&str; 3] = ["Marlpit", "Cinderhollow", "Gullwing"];

/// Bought on the market board recently, so item pages can mark it.
pub(super) const PURCHASES: [(&str, bool, i32, i32, i64); 5] = [
    ("Iron Ingot", false, 40, 88, 3),
    ("Iron Ingot", true, 12, 160, 19),
    ("Courtly Lover's Hairpin of Aiming", true, 1, 214_000, 26),
    ("Moqueca", true, 30, 690, 5),
    ("Glade Chandelier", false, 1, 36_500, 11),
];

pub(super) struct Need {
    pub item: &'static str,
    pub hq: Option<bool>,
    pub need: i64,
    pub have: i64,
    pub target: Option<i64>,
}

const fn need(item: &'static str, hq: Option<bool>, need: i64, have: i64) -> Need {
    Need {
        item,
        hq,
        need,
        have,
        target: None,
    }
}

const fn below(item: &'static str, hq: Option<bool>, amount: i64, have: i64, gil: i64) -> Need {
    Need {
        target: Some(gil),
        ..need(item, hq, amount, have)
    }
}

pub(super) const RAID_FOOD: [Need; 6] = [
    below("Moqueca", Some(true), 40, 30, 700),
    below("Grade 4 Gemdraught of Dexterity", Some(true), 60, 18, 3_200),
    need("Grade 3 Gemdraught of Dexterity", Some(true), 20, 20),
    below("Caramel Popcorn", Some(true), 40, 0, 600),
    need("Mate Cookie", Some(true), 40, 12),
    need("Savage Might Materia XII", None, 10, 4),
];

pub(super) const COTTAGE: [Need; 5] = [
    need("Glade Chandelier", None, 1, 1),
    need("Glade Canopy Bed", None, 1, 1),
    need("Glade Blossom Rug", None, 2, 2),
    need("Glade Bookshelf", None, 3, 3),
    need("Moogle Letter Box", None, 1, 1),
];

pub(super) const RESTOCK: [Need; 7] = [
    need("Iron Ingot", Some(false), 200, 60),
    below("Cobalt Ingot", None, 99, 0, 380),
    need("Darksteel Ingot", None, 60, 0),
    need("Potash", None, 99, 0),
    need("Growth Formula Alpha", None, 99, 40),
    below("General-purpose Jet Black Dye", None, 2, 0, 390_000),
    need("Silk Thread", None, 99, 99),
];

pub(super) const GLAMOUR: [Need; 3] = [
    need("Courtly Lover's Hairpin of Aiming", None, 1, 0),
    need("Thavnairian Bustier", None, 1, 1),
    need("General-purpose Pure White Dye", None, 3, 1),
];

pub(super) const MAPS: [Need; 3] = [
    need("Baked Eggplant", Some(true), 24, 8),
    need("Pineapple Orange Jelly", Some(true), 24, 24),
    need("Grade 4 Gemdraught of Dexterity", Some(true), 16, 0),
];

/// Things to make, and how many are done.
pub(super) const WORKSHOP: [(&str, i64, i64); 3] = [
    ("Claro Walnut Fishing Rod", 2, 1),
    ("Ra'Kaznar Ingot", 12, 3),
    ("Glade Chandelier", 1, 0),
];

pub(super) fn every_item() -> impl Iterator<Item = &'static str> {
    let shelves = PEOPLE
        .iter()
        .flat_map(|person| person.shops)
        .chain([&UNASSIGNED])
        .flat_map(|shop| shop.stock)
        .map(|stock| stock.item);
    let lists = RAID_FOOD
        .iter()
        .chain(&COTTAGE)
        .chain(&RESTOCK)
        .chain(&GLAMOUR)
        .chain(&MAPS)
        .map(|need| need.item);
    shelves
        .chain(lists)
        .chain(PRIVATE_STOCK.iter().map(|(item, ..)| *item))
        .chain(PURCHASES.iter().map(|(item, ..)| *item))
        .chain(WORKSHOP.iter().map(|(item, ..)| *item))
}
