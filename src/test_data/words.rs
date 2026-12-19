//! Daftar kata bahasa Inggris kecil untuk nilai palsu (D1: tanpa crate `fake`).
//! Semua nama perusahaan dan jalan rekaan; domain email/URL memakai domain
//! cadangan RFC 2606 agar tidak pernah menunjuk alamat sungguhan.

pub const FIRST_NAMES: &[&str] = &[
    "Ada", "Alan", "Alice", "Amara", "Anna", "Ben", "Bianca", "Carlos", "Chen", "Chloe", "Daniel",
    "Diana", "Elena", "Emil", "Emma", "Farah", "Felix", "Grace", "Hana", "Hugo", "Ibrahim", "Ines",
    "Isaac", "Ivy", "Jack", "Jamal", "Julia", "Kai", "Kenji", "Lara", "Leo", "Lina", "Lucas",
    "Maya", "Mei", "Mila", "Nadia", "Noah", "Nora", "Omar", "Oscar", "Paula", "Priya", "Quinn",
    "Rafael", "Rosa", "Ryan", "Sara", "Sofia", "Tariq", "Theo", "Uma", "Victor", "Wen", "Yara",
    "Yusuf", "Zara", "Zoe",
];

pub const LAST_NAMES: &[&str] = &[
    "Adams", "Ahmed", "Alvarez", "Baker", "Bauer", "Brown", "Campbell", "Chen", "Costa", "Diaz",
    "Dubois", "Evans", "Fischer", "Garcia", "Gupta", "Hall", "Hansen", "Hughes", "Ibrahim", "Ito",
    "Jensen", "Johnson", "Kim", "Kowalski", "Lee", "Lopez", "Martin", "Meyer", "Moreau", "Murphy",
    "Nakamura", "Nguyen", "Novak", "Okafor", "Olsen", "Park", "Patel", "Pereira", "Rossi", "Santos",
    "Schmidt", "Silva", "Singh", "Smith", "Suzuki", "Tanaka", "Taylor", "Walker", "Wang", "Weber",
    "Wilson", "Wright", "Yamamoto", "Young", "Zhang",
];

pub const CITIES: &[&str] = &[
    "Amsterdam", "Athens", "Austin", "Bangkok", "Barcelona", "Berlin", "Bogota", "Boston",
    "Brisbane", "Cairo", "Cape Town", "Chicago", "Copenhagen", "Denver", "Dublin", "Edinburgh",
    "Hamburg", "Helsinki", "Istanbul", "Jakarta", "Kyoto", "Lagos", "Lima", "Lisbon", "London",
    "Lyon", "Madrid", "Manila", "Melbourne", "Mexico City", "Milan", "Montreal", "Mumbai",
    "Nairobi", "Osaka", "Oslo", "Paris", "Porto", "Prague", "Seattle", "Seoul", "Singapore",
    "Stockholm", "Sydney", "Taipei", "Tokyo", "Toronto", "Valencia", "Vienna", "Warsaw", "Zurich",
];

pub const STREETS: &[&str] = &[
    "Acacia Avenue", "Birch Lane", "Bridge Street", "Cedar Road", "Chapel Street", "Church Lane",
    "Elm Street", "Garden Road", "Hill Street", "Lake View", "Maple Avenue", "Market Square",
    "Meadow Lane", "Mill Road", "North Street", "Oak Avenue", "Orchard Way", "Park Road",
    "Pine Street", "Queen Street", "River Road", "School Lane", "Station Road", "Sunset Boulevard",
    "Victoria Road", "Willow Way",
];

pub const COUNTRIES: &[&str] = &[
    "Argentina", "Australia", "Austria", "Brazil", "Canada", "Chile", "Denmark", "Egypt", "Finland",
    "France", "Germany", "Greece", "India", "Indonesia", "Ireland", "Italy", "Japan", "Kenya",
    "Mexico", "Netherlands", "New Zealand", "Nigeria", "Norway", "Peru", "Poland", "Portugal",
    "Singapore", "South Korea", "Spain", "Sweden", "Switzerland", "Thailand", "United Kingdom",
    "United States", "Vietnam",
];

/// Awalan dan akhiran nama perusahaan rekaan.
pub const COMPANY_PREFIXES: &[&str] = &[
    "Acorn", "Blue Harbor", "Brightline", "Cedar", "Copperleaf", "Silver Fern", "Granite",
    "Harborview", "Ironwood", "Juniper", "Lighthouse", "Maple Grove", "Northgate", "Oakridge",
    "Pinecrest", "Redwood", "Riverstone", "Stonebridge", "Summit", "Willowbrook",
];

pub const COMPANY_SUFFIXES: &[&str] = &[
    "Analytics", "Consulting", "Foods", "Group", "Holdings", "Industries", "Labs", "Logistics",
    "Media", "Partners", "Studios", "Systems", "Supply", "Trading", "Ventures", "Works",
];

pub const WORDS: &[&str] = &[
    "alpha", "amber", "anchor", "apple", "arrow", "autumn", "basic", "beacon", "berry", "bold",
    "breeze", "bright", "bronze", "canvas", "carbon", "cloud", "coral", "cosmic", "crisp",
    "crystal", "daily", "delta", "eagle", "echo", "ember", "fresh", "frost", "galaxy", "garden",
    "giant", "golden", "harbor", "honey", "horizon", "indigo", "island", "jade", "jet", "keen",
    "lemon", "light", "lunar", "magic", "marble", "meadow", "metro", "mint", "modern", "nova",
    "ocean", "olive", "orbit", "pearl", "pixel", "planet", "plain", "prime", "quartz", "quick",
    "rapid", "river", "rocket", "royal", "rustic", "sage", "scarlet", "shadow", "silent", "simple",
    "solar", "spark", "spring", "steady", "stone", "storm", "summer", "sunny", "swift", "tango",
    "terra", "tidal", "timber", "token", "total", "urban", "valley", "velvet", "vivid", "wave",
    "white", "wild", "winter", "wonder", "zen", "zero",
];

/// Domain cadangan (RFC 2606) untuk email dan URL.
pub const DOMAINS: &[&str] = &["example.com", "example.org", "example.net"];
