//! Curated Emoji & Apple/Developer Symbol picker catalog with fast search
//! and recently-used tracking.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub keywords: &'static str,
    pub category: &'static str,
}

/// Detects `emoji`, `emoji <q>`, or `:<q>` queries (excluding drive paths and URLs).
pub fn parse_emoji_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "emoji" || lower == "emojis" || lower == "symbols" {
        return Some("");
    }
    if let Some(rest) = trimmed
        .strip_prefix("emoji ")
        .or_else(|| trimmed.strip_prefix("Emoji "))
    {
        return Some(rest.trim());
    }
    if let Some(rest) = trimmed.strip_prefix(':') {
        if rest.is_empty() {
            return Some("");
        }
        if !rest.contains('/')
            && !rest.contains('\\')
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
        {
            return Some(rest.trim());
        }
    }
    None
}

#[allow(dead_code)]
pub fn all_emojis() -> &'static [EmojiEntry] {
    CATALOG
}

/// Returns matching emojis/symbols. When `query` is empty, recently used entries appear first.
pub fn search_emojis(query: &str, recent: &[String]) -> Vec<&'static EmojiEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        let mut out = Vec::with_capacity(CATALOG.len());
        for glyph in recent {
            if let Some(entry) = CATALOG.iter().find(|e| e.glyph == glyph.as_str()) {
                out.push(entry);
            }
        }
        for entry in CATALOG {
            if !recent.iter().any(|g| g == entry.glyph) {
                out.push(entry);
            }
        }
        return out;
    }

    let mut scored: Vec<(i32, &'static EmojiEntry)> = CATALOG
        .iter()
        .filter_map(|entry| {
            let name_l = entry.name.to_ascii_lowercase();
            let kw_l = entry.keywords.to_ascii_lowercase();
            let cat_l = entry.category.to_ascii_lowercase();
            let mut score = if entry.glyph == q {
                1200
            } else if name_l == q {
                1000
            } else if name_l.starts_with(&q) {
                800
            } else if kw_l.split(' ').any(|w| w == q) {
                750
            } else if name_l.contains(&q) {
                550
            } else if kw_l.contains(&q) {
                420
            } else if cat_l.contains(&q) {
                200
            } else {
                return None;
            };
            if let Some(pos) = recent.iter().position(|g| g == entry.glyph) {
                score += 120 - (pos as i32 * 4).min(100);
            }
            Some((score, entry))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(b.1.name)));
    scored.into_iter().map(|(_, e)| e).collect()
}

macro_rules! e {
    ($g:literal, $n:literal, $k:literal, $c:literal) => {
        EmojiEntry {
            glyph: $g,
            name: $n,
            keywords: $k,
            category: $c,
        }
    };
}

const CATALOG: &[EmojiEntry] = &[
    // --- Apple, Keyboard & Dev Symbols ---
    e!(
        "⌘",
        "Command Key",
        "cmd apple mac meta key symbol",
        "Symbols"
    ),
    e!("⌥", "Option Key", "alt mac key symbol", "Symbols"),
    e!("⇧", "Shift Key", "shift key arrow symbol", "Symbols"),
    e!("⌃", "Control Key", "ctrl caret key symbol", "Symbols"),
    e!(
        "↵",
        "Return Key",
        "enter return newline key symbol",
        "Symbols"
    ),
    e!(
        "⌫",
        "Delete Key",
        "backspace delete erase key symbol",
        "Symbols"
    ),
    e!("⇥", "Tab Key", "tab indent key symbol", "Symbols"),
    e!("⎋", "Escape Key", "esc escape key symbol", "Symbols"),
    e!("␣", "Space Key", "spacebar key symbol", "Symbols"),
    e!("→", "Right Arrow", "arrow right next", "Symbols"),
    e!("←", "Left Arrow", "arrow left back prev", "Symbols"),
    e!("↑", "Up Arrow", "arrow up", "Symbols"),
    e!("↓", "Down Arrow", "arrow down", "Symbols"),
    e!("↔", "Left Right Arrow", "arrow horizontal both", "Symbols"),
    e!("↕", "Up Down Arrow", "arrow vertical both", "Symbols"),
    e!("⇒", "Double Right Arrow", "implies arrow fat", "Symbols"),
    e!("✓", "Check Mark", "check tick yes done ok", "Symbols"),
    e!("✔", "Heavy Check Mark", "check tick yes bold", "Symbols"),
    e!("✗", "Ballot X", "cross x no fail cancel", "Symbols"),
    e!("✘", "Heavy Ballot X", "cross x no bold", "Symbols"),
    e!("•", "Bullet", "bullet dot list", "Symbols"),
    e!("·", "Middle Dot", "interpunct dot separator", "Symbols"),
    e!("—", "Em Dash", "emdash dash hyphen long", "Symbols"),
    e!("–", "En Dash", "endash dash range", "Symbols"),
    e!("…", "Ellipsis", "dots three ellipsis", "Symbols"),
    e!("©", "Copyright", "copyright legal c", "Symbols"),
    e!("®", "Registered", "registered trademark r", "Symbols"),
    e!("™", "Trademark", "tm trademark brand", "Symbols"),
    e!("°", "Degree", "degree temp angle celsius", "Symbols"),
    e!("±", "Plus Minus", "plusminus math tolerance", "Symbols"),
    e!("×", "Multiplication", "times multiply math x", "Symbols"),
    e!("÷", "Division", "divide math slash", "Symbols"),
    e!("≠", "Not Equal", "neq unequal math", "Symbols"),
    e!("≈", "Almost Equal", "approx about math", "Symbols"),
    e!("≤", "Less or Equal", "lte math", "Symbols"),
    e!("≥", "Greater or Equal", "gte math", "Symbols"),
    e!("∞", "Infinity", "infinite forever math", "Symbols"),
    e!("§", "Section Sign", "section legal paragraph", "Symbols"),
    e!("¶", "Pilcrow", "paragraph sign", "Symbols"),
    e!("★", "Filled Star", "star favorite rating", "Symbols"),
    e!("☆", "Outline Star", "star empty rating", "Symbols"),
    e!("€", "Euro Sign", "euro currency money", "Symbols"),
    e!("£", "Pound Sign", "gbp pound currency money", "Symbols"),
    e!("¥", "Yen Sign", "jpy cny yen currency money", "Symbols"),
    e!("₹", "Rupee Sign", "inr rupee currency money", "Symbols"),
    e!("₿", "Bitcoin Sign", "btc crypto currency", "Symbols"),
    e!("", "Apple Logo", "apple mac logo", "Symbols"),
    e!("λ", "Lambda", "lambda greek functional", "Symbols"),
    e!("π", "Pi", "pi math greek", "Symbols"),
    e!("Δ", "Delta", "delta diff change greek", "Symbols"),
    e!("Ω", "Omega", "omega ohm greek", "Symbols"),
    e!("μ", "Micro Mu", "micro mu greek", "Symbols"),
    // --- Smileys & Emotion ---
    e!("😀", "Grinning Face", "smile happy grin joy", "Smileys"),
    e!("😃", "Grinning Face Big Eyes", "smile happy", "Smileys"),
    e!(
        "😄",
        "Grinning Face Smiling Eyes",
        "smile happy laugh",
        "Smileys"
    ),
    e!("😁", "Beaming Face", "grin teeth happy", "Smileys"),
    e!(
        "😅",
        "Grinning Sweat",
        "phew relief nervous laugh",
        "Smileys"
    ),
    e!(
        "😂",
        "Face with Tears of Joy",
        "lol lmao laugh crying funny",
        "Smileys"
    ),
    e!(
        "🤣",
        "Rolling on the Floor Laughing",
        "rofl lol lmao funny",
        "Smileys"
    ),
    e!(
        "😊",
        "Smiling Face Smiling Eyes",
        "blush happy warm",
        "Smileys"
    ),
    e!("😇", "Smiling Face Halo", "angel innocent good", "Smileys"),
    e!("🙂", "Slightly Smiling Face", "smile ok fine", "Smileys"),
    e!("🙃", "Upside Down Face", "sarcasm silly ironic", "Smileys"),
    e!("😉", "Winking Face", "wink flirt joke", "Smileys"),
    e!("😌", "Relieved Face", "calm peace relief", "Smileys"),
    e!("😍", "Heart Eyes", "love crush adore", "Smileys"),
    e!(
        "🥰",
        "Smiling Face with Hearts",
        "love affectionate cute",
        "Smileys"
    ),
    e!("😘", "Face Blowing a Kiss", "kiss love", "Smileys"),
    e!("😋", "Face Savoring Food", "yum delicious tasty", "Smileys"),
    e!(
        "😜",
        "Winking Face Tongue",
        "playful silly crazy",
        "Smileys"
    ),
    e!("🤪", "Zany Face", "goofy wild silly", "Smileys"),
    e!("🤨", "Raised Eyebrow", "skeptical sus doubt", "Smileys"),
    e!(
        "🧐",
        "Face with Monocle",
        "inspect curious detective",
        "Smileys"
    ),
    e!("🤓", "Nerd Face", "geek glasses smart code", "Smileys"),
    e!(
        "😎",
        "Smiling Face Sunglasses",
        "cool shades awesome",
        "Smileys"
    ),
    e!("🤩", "Star Struck", "amazed wow star eyes", "Smileys"),
    e!(
        "🥳",
        "Partying Face",
        "party celebrate birthday hooray",
        "Smileys"
    ),
    e!("😏", "Smirking Face", "smirk smug sly", "Smileys"),
    e!("😒", "Unamused Face", "meh annoyed bored", "Smileys"),
    e!("😞", "Disappointed Face", "sad down", "Smileys"),
    e!("😔", "Pensive Face", "sad sorry thoughtful", "Smileys"),
    e!("😟", "Worried Face", "concern anxious", "Smileys"),
    e!("😕", "Confused Face", "huh unsure", "Smileys"),
    e!("🙁", "Slightly Frowning Face", "sad frown", "Smileys"),
    e!("😣", "Persevering Face", "struggle", "Smileys"),
    e!("😖", "Confounded Face", "frustrated", "Smileys"),
    e!("😫", "Tired Face", "exhausted", "Smileys"),
    e!("😩", "Weary Face", "ugh tired", "Smileys"),
    e!("🥺", "Pleading Face", "please puppy eyes", "Smileys"),
    e!("😢", "Crying Face", "sad tear", "Smileys"),
    e!("😭", "Loudly Crying Face", "sob cry sad", "Smileys"),
    e!("😤", "Face with Steam", "triumph mad hmph", "Smileys"),
    e!("😠", "Angry Face", "mad annoyed", "Smileys"),
    e!("😡", "Pouting Face", "rage furious angry", "Smileys"),
    e!("🤯", "Exploding Head", "mindblown shocked boom", "Smileys"),
    e!("😳", "Flushed Face", "embarrassed surprised", "Smileys"),
    e!("🥵", "Hot Face", "heat sweat spicy", "Smileys"),
    e!("🥶", "Cold Face", "freezing chill ice", "Smileys"),
    e!(
        "😱",
        "Face Screaming in Fear",
        "omg scared shock",
        "Smileys"
    ),
    e!("😨", "Fearful Face", "scared afraid", "Smileys"),
    e!("😰", "Anxious Face with Sweat", "nervous stress", "Smileys"),
    e!("🤗", "Hugging Face", "hug warm welcome", "Smileys"),
    e!("🤔", "Thinking Face", "hmm think ponder wonder", "Smileys"),
    e!("🤭", "Face with Hand Over Mouth", "oops giggle", "Smileys"),
    e!("🤫", "Shushing Face", "shh quiet secret", "Smileys"),
    e!("😶", "Face Without Mouth", "speechless silent", "Smileys"),
    e!("😐", "Neutral Face", "meh poker blank", "Smileys"),
    e!("😑", "Expressionless Face", "deadpan blank", "Smileys"),
    e!("😬", "Grimacing Face", "yikes awkward cringe", "Smileys"),
    e!(
        "🙄",
        "Face with Rolling Eyes",
        "eyeroll whatever",
        "Smileys"
    ),
    e!("😮", "Face with Open Mouth", "wow oh surprised", "Smileys"),
    e!("😴", "Sleeping Face", "zzz sleep tired", "Smileys"),
    e!("🤤", "Drooling Face", "hungry want", "Smileys"),
    e!("🤢", "Nauseated Face", "sick gross", "Smileys"),
    e!("🤧", "Sneezing Face", "achoo cold sick", "Smileys"),
    e!("🤒", "Face with Thermometer", "fever ill sick", "Smileys"),
    e!("🤠", "Cowboy Hat Face", "yeehaw western", "Smileys"),
    e!("🥸", "Disguised Face", "incognito spy", "Smileys"),
    e!("👻", "Ghost", "spooky halloween boo", "Smileys"),
    e!("💀", "Skull", "dead rip lol skull", "Smileys"),
    e!("👽", "Alien", "ufo space", "Smileys"),
    e!("🤖", "Robot", "bot ai machine tech", "Smileys"),
    e!("💩", "Pile of Poo", "poop crap bug", "Smileys"),
    e!("❤️", "Red Heart", "love heart like", "Smileys"),
    e!("🧡", "Orange Heart", "love heart orange", "Smileys"),
    e!("💛", "Yellow Heart", "love heart yellow", "Smileys"),
    e!("💚", "Green Heart", "love heart green", "Smileys"),
    e!("💙", "Blue Heart", "love heart blue", "Smileys"),
    e!("💜", "Purple Heart", "love heart purple", "Smileys"),
    e!("🖤", "Black Heart", "love heart black dark", "Smileys"),
    e!("🤍", "White Heart", "love heart white", "Smileys"),
    e!("💔", "Broken Heart", "sad breakup", "Smileys"),
    e!("💯", "Hundred Points", "100 perfect score", "Smileys"),
    // --- Gestures & People ---
    e!("👍", "Thumbs Up", "yes ok approve like +1", "Gestures"),
    e!("👎", "Thumbs Down", "no reject dislike -1", "Gestures"),
    e!(
        "👏",
        "Clapping Hands",
        "applause bravo congrats",
        "Gestures"
    ),
    e!("🙌", "Raising Hands", "hooray celebrate praise", "Gestures"),
    e!(
        "🙏",
        "Folded Hands",
        "please thanks pray namaste",
        "Gestures"
    ),
    e!("🤝", "Handshake", "deal agree partner", "Gestures"),
    e!("👋", "Waving Hand", "hello hi bye wave", "Gestures"),
    e!("👌", "OK Hand", "ok perfect nice", "Gestures"),
    e!("✌️", "Victory Hand", "peace v two", "Gestures"),
    e!("🤞", "Crossed Fingers", "luck hope wish", "Gestures"),
    e!("🤟", "Love You Gesture", "rock love", "Gestures"),
    e!("🤙", "Call Me Hand", "shaka hang loose", "Gestures"),
    e!(
        "👉",
        "Backhand Pointing Right",
        "point right here",
        "Gestures"
    ),
    e!("👈", "Backhand Pointing Left", "point left", "Gestures"),
    e!("👆", "Backhand Pointing Up", "point up above", "Gestures"),
    e!(
        "👇",
        "Backhand Pointing Down",
        "point down below",
        "Gestures"
    ),
    e!("☝️", "Index Pointing Up", "one wait idea", "Gestures"),
    e!("✋", "Raised Hand", "stop high five", "Gestures"),
    e!("💪", "Flexed Biceps", "strong muscle power gym", "Gestures"),
    e!("🧠", "Brain", "smart think ai intelligence", "Gestures"),
    e!("👀", "Eyes", "look see watch review", "Gestures"),
    e!("🫶", "Heart Hands", "love thanks appreciate", "Gestures"),
    e!("🫡", "Saluting Face", "yes sir respect salute", "Gestures"),
    e!("🤷", "Person Shrugging", "shrug dunno idk", "Gestures"),
    e!("🤦", "Person Facepalming", "facepalm doh", "Gestures"),
    e!("🧑‍💻", "Technologist", "dev programmer coder", "Gestures"),
    // --- Objects, Tech & Dev ---
    e!("🚀", "Rocket", "launch ship deploy fast space", "Objects"),
    e!("🔥", "Fire", "hot lit flame trending", "Objects"),
    e!("✨", "Sparkles", "magic clean new shine ai", "Objects"),
    e!(
        "⚡",
        "High Voltage",
        "fast lightning zap energy power",
        "Objects"
    ),
    e!(
        "🎉",
        "Party Popper",
        "tada celebrate release congrats",
        "Objects"
    ),
    e!("🎊", "Confetti Ball", "party celebrate", "Objects"),
    e!("🏆", "Trophy", "win award prize best", "Objects"),
    e!("🥇", "First Place Medal", "gold winner 1st", "Objects"),
    e!("🎯", "Direct Hit", "target goal bullseye focus", "Objects"),
    e!("💡", "Light Bulb", "idea tip bright insight", "Objects"),
    e!("🐛", "Bug", "bug issue debug fix", "Objects"),
    e!("🔧", "Wrench", "fix tool config settings", "Objects"),
    e!("🔨", "Hammer", "build tool construct", "Objects"),
    e!("⚙️", "Gear", "settings config preferences", "Objects"),
    e!(
        "🛠️",
        "Hammer and Wrench",
        "tools build maintenance",
        "Objects"
    ),
    e!("📦", "Package", "box crate npm release bundle", "Objects"),
    e!("💻", "Laptop", "computer dev macbook pc", "Objects"),
    e!(
        "🖥️",
        "Desktop Computer",
        "monitor screen workstation",
        "Objects"
    ),
    e!("⌨️", "Keyboard", "type keys shortcut", "Objects"),
    e!("🖱️", "Computer Mouse", "click cursor", "Objects"),
    e!("📱", "Mobile Phone", "iphone smartphone app", "Objects"),
    e!("🔋", "Battery", "power charge", "Objects"),
    e!("🔌", "Electric Plug", "plugin connect power", "Objects"),
    e!(
        "🔍",
        "Magnifying Glass Left",
        "search find spotlight lookup",
        "Objects"
    ),
    e!(
        "🔎",
        "Magnifying Glass Right",
        "search zoom inspect",
        "Objects"
    ),
    e!("🔒", "Locked", "security private lock auth", "Objects"),
    e!("🔓", "Unlocked", "open unlock", "Objects"),
    e!("🔑", "Key", "password secret api auth", "Objects"),
    e!("🛡️", "Shield", "security protect safe", "Objects"),
    e!("📝", "Memo", "note write edit docs", "Objects"),
    e!("📋", "Clipboard", "paste copy list", "Objects"),
    e!("📌", "Pushpin", "pin favorite stick", "Objects"),
    e!("📎", "Paperclip", "attach file link", "Objects"),
    e!("🔗", "Link", "url chain quicklink", "Objects"),
    e!("📁", "File Folder", "folder directory", "Objects"),
    e!("📂", "Open File Folder", "folder open directory", "Objects"),
    e!("📄", "Page Facing Up", "file document", "Objects"),
    e!("📚", "Books", "docs documentation read", "Objects"),
    e!("🔖", "Bookmark", "save tag", "Objects"),
    e!("🏷️", "Label", "tag release version", "Objects"),
    e!("📊", "Bar Chart", "analytics stats metrics", "Objects"),
    e!("📈", "Chart Increasing", "growth up stonks", "Objects"),
    e!("📉", "Chart Decreasing", "drop down decline", "Objects"),
    e!("📅", "Calendar", "date schedule event", "Objects"),
    e!("⏰", "Alarm Clock", "time reminder timer", "Objects"),
    e!("⏱️", "Stopwatch", "benchmark perf timer", "Objects"),
    e!("⏳", "Hourglass", "wait loading pending", "Objects"),
    e!("🧪", "Test Tube", "test lab experiment qa", "Objects"),
    e!("🧬", "DNA", "core architecture", "Objects"),
    e!("🎨", "Artist Palette", "design color art ui", "Objects"),
    e!("🎵", "Musical Note", "music song audio", "Objects"),
    e!("🎧", "Headphone", "audio listen podcast", "Objects"),
    e!("📷", "Camera", "photo screenshot", "Objects"),
    e!("🎬", "Clapper Board", "video movie render", "Objects"),
    e!("💬", "Speech Balloon", "chat message comment", "Objects"),
    e!("📧", "E-Mail", "mail email inbox", "Objects"),
    e!("🔔", "Bell", "notification alert ping", "Objects"),
    e!("🔕", "Bell with Slash", "mute silent dnd", "Objects"),
    e!("🗑️", "Wastebasket", "trash delete bin remove", "Objects"),
    e!("🧹", "Broom", "clean refactor sweep", "Objects"),
    e!("🎁", "Wrapped Gift", "present bonus", "Objects"),
    e!("💰", "Money Bag", "cash rich price", "Objects"),
    e!("💳", "Credit Card", "pay billing", "Objects"),
    // --- Status & Indicators ---
    e!(
        "✅",
        "Check Mark Button",
        "done pass ok yes green",
        "Status"
    ),
    e!("❌", "Cross Mark", "no fail error wrong red", "Status"),
    e!("⚠️", "Warning", "alert caution warn yellow", "Status"),
    e!("ℹ️", "Information", "info details help", "Status"),
    e!("🚫", "Prohibited", "ban block forbidden no", "Status"),
    e!("⛔", "No Entry", "stop blocked", "Status"),
    e!("❓", "Question Mark", "help what ask", "Status"),
    e!("❗", "Exclamation Mark", "important alert bang", "Status"),
    e!("🔴", "Red Circle", "red dot status error", "Status"),
    e!("🟠", "Orange Circle", "orange dot status", "Status"),
    e!("🟡", "Yellow Circle", "yellow dot status pending", "Status"),
    e!("🟢", "Green Circle", "green dot status online ok", "Status"),
    e!("🔵", "Blue Circle", "blue dot status", "Status"),
    e!("🟣", "Purple Circle", "purple dot status", "Status"),
    e!("⚪", "White Circle", "white dot", "Status"),
    e!("⚫", "Black Circle", "black dot", "Status"),
    e!("➕", "Plus", "add new create", "Status"),
    e!("➖", "Minus", "remove subtract", "Status"),
    e!(
        "🔄",
        "Counterclockwise Arrows",
        "refresh sync reload",
        "Status"
    ),
    e!("♻️", "Recycling Symbol", "recycle reuse green", "Status"),
    e!("🏁", "Chequered Flag", "finish done race", "Status"),
    e!("🚩", "Triangular Flag", "flag issue report", "Status"),
    e!("▶️", "Play Button", "play start media", "Status"),
    e!("⏸️", "Pause Button", "pause media", "Status"),
    e!("⏭️", "Next Track Button", "next skip media", "Status"),
    e!("⏮️", "Last Track Button", "prev previous media", "Status"),
    e!("🔊", "Speaker High Volume", "volume sound loud", "Status"),
    e!("🔇", "Muted Speaker", "mute silent audio", "Status"),
    // --- Nature, Weather & Food ---
    e!("☀️", "Sun", "sunny light mode day bright", "Nature"),
    e!("🌙", "Crescent Moon", "night dark mode sleep", "Nature"),
    e!("⭐", "Star", "star favorite night", "Nature"),
    e!("🌟", "Glowing Star", "sparkle star shine", "Nature"),
    e!("🌈", "Rainbow", "color pride", "Nature"),
    e!("☁️", "Cloud", "weather sync", "Nature"),
    e!("🌧️", "Cloud with Rain", "rain weather", "Nature"),
    e!("❄️", "Snowflake", "cold winter freeze", "Nature"),
    e!("🌊", "Water Wave", "ocean sea flow", "Nature"),
    e!("🌱", "Seedling", "grow start new", "Nature"),
    e!("🌿", "Herb", "leaf nature green", "Nature"),
    e!("🌳", "Deciduous Tree", "tree forest", "Nature"),
    e!("🌸", "Cherry Blossom", "flower spring pink", "Nature"),
    e!("🌻", "Sunflower", "flower yellow", "Nature"),
    e!("🐶", "Dog Face", "puppy pet dog", "Nature"),
    e!("🐱", "Cat Face", "kitty pet cat", "Nature"),
    e!("🦊", "Fox", "fox clever", "Nature"),
    e!("🐻", "Bear", "bear animal", "Nature"),
    e!("🐼", "Panda", "panda cute", "Nature"),
    e!("🦁", "Lion", "lion king", "Nature"),
    e!("🦀", "Crab", "rust ferris crab", "Nature"),
    e!("🐍", "Snake", "python snake", "Nature"),
    e!("🐝", "Honeybee", "bee busy", "Nature"),
    e!("🦋", "Butterfly", "butterfly pretty", "Nature"),
    e!("☕", "Hot Beverage", "coffee tea cafe break", "Food"),
    e!("🍵", "Teacup", "matcha green tea", "Food"),
    e!("🍺", "Beer Mug", "cheers drink pub", "Food"),
    e!("🥂", "Clinking Glasses", "cheers toast celebrate", "Food"),
    e!("🍕", "Pizza", "food slice dinner", "Food"),
    e!("🍔", "Hamburger", "burger food lunch", "Food"),
    e!("🌮", "Taco", "food mexican", "Food"),
    e!("🍣", "Sushi", "food japanese", "Food"),
    e!("🍜", "Steaming Bowl", "ramen noodles soup", "Food"),
    e!("🍰", "Shortcake", "cake birthday dessert", "Food"),
    e!("🍪", "Cookie", "snack sweet browser", "Food"),
    e!("🍎", "Red Apple", "apple fruit mac", "Food"),
    e!("🥑", "Avocado", "food green healthy", "Food"),
    e!(
        "🌍",
        "Globe Europe-Africa",
        "world earth web global",
        "Travel"
    ),
    e!("🌎", "Globe Americas", "world earth global", "Travel"),
    e!("🌏", "Globe Asia-Australia", "world earth global", "Travel"),
    e!("🏠", "House", "home", "Travel"),
    e!("🏢", "Office Building", "work company", "Travel"),
    e!("✈️", "Airplane", "flight travel trip", "Travel"),
    e!("🚗", "Automobile", "car drive", "Travel"),
    e!("🧭", "Compass", "navigate explore direction", "Travel"),
    e!("🗺️", "World Map", "maps location", "Travel"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_rich_coverage() {
        assert!(all_emojis().len() >= 240);
    }

    #[test]
    fn emoji_query_parser_handles_prefixes_and_ignores_paths() {
        assert_eq!(parse_emoji_query("emoji"), Some(""));
        assert_eq!(parse_emoji_query("emoji rocket"), Some("rocket"));
        assert_eq!(parse_emoji_query(":fire"), Some("fire"));
        assert_eq!(parse_emoji_query("C:\\Users"), None);
        assert_eq!(parse_emoji_query("https://example.com"), None);
    }

    #[test]
    fn search_ranks_matches_and_recent_first() {
        let hits = search_emojis("command", &[]);
        assert_eq!(hits[0].glyph, "⌘");

        let recent = vec!["🚀".to_string()];
        let all = search_emojis("", &recent);
        assert_eq!(all[0].glyph, "🚀");
    }
}
