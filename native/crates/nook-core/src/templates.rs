//! Starting points for a new space, as the web app has them: Nook's own templates, and a Discord
//! server template. Each is written into the space this person just made, as if they had set it
//! all up by hand. A Discord template brings its name, its roles as levels, and its channels with
//! who may see each, in Discord's order. No messages and no people: a template has neither.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::bytes::random_hex;
use crate::clean::{clean_channel, DEFAULT_CHANNEL, DEFAULT_VOICE, MAX_ORDER};
use crate::log::{ChannelInfo, Level, MEMBER, PERMISSIONS};
use crate::room_chat::RoomChat;

pub struct TemplateChannel {
    pub name: &'static str,
    pub topic: &'static str,
    pub media_only: bool,
    pub no_talking: bool,
}

pub struct SpaceTemplate {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    /// A name to give as an example.
    pub example: &'static str,
    pub text: &'static [TemplateChannel],
    pub voice: &'static [TemplateChannel],
    pub notes: &'static [(&'static str, &'static str)],
}

const fn ch(name: &'static str, topic: &'static str) -> TemplateChannel {
    TemplateChannel { name, topic, media_only: false, no_talking: false }
}
const fn media(name: &'static str, topic: &'static str) -> TemplateChannel {
    TemplateChannel { name, topic, media_only: true, no_talking: false }
}
const fn listen(name: &'static str, topic: &'static str) -> TemplateChannel {
    TemplateChannel { name, topic, media_only: false, no_talking: true }
}

pub const TEMPLATES: &[SpaceTemplate] = &[
    SpaceTemplate {
        id: "scratch",
        title: "Start from scratch",
        about: "One text channel and one voice channel. Add the rest as you go.",
        example: "My space",
        text: &[ch(DEFAULT_CHANNEL, "")],
        voice: &[ch(DEFAULT_VOICE, "")],
        notes: &[],
    },
    SpaceTemplate {
        id: "friends",
        title: "Friends",
        about: "Hang out, share memes and photos, and make plans.",
        example: "The group chat",
        text: &[ch(DEFAULT_CHANNEL, "Say hi. Talk about anything."), ch("memes", "The funny stuff."), media("photos", "Pictures and videos from your days out."), ch("plans", "Where, when and who is in.")],
        voice: &[ch(DEFAULT_VOICE, ""), ch("late-night", "")],
        notes: &[],
    },
    SpaceTemplate {
        id: "gaming",
        title: "Gaming group",
        about: "Find a team, share clips, and jump into voice together.",
        example: "Squad goals",
        text: &[ch(DEFAULT_CHANNEL, "Talk about anything."), ch("looking-for-group", "Say what you want to play, and when."), media("clips", "Your best plays and your worst ones."), ch("patch-notes", "Updates, news and leaks.")],
        voice: &[ch(DEFAULT_VOICE, ""), ch("squad-1", ""), ch("squad-2", ""), ch("afk", "")],
        notes: &[],
    },
    SpaceTemplate {
        id: "study",
        title: "Study group",
        about: "Help with homework, a place for notes, and a quiet room.",
        example: "Study hall",
        text: &[ch(DEFAULT_CHANNEL, "Talk about anything."), ch("homework-help", "Ask a question. Show what you tried."), ch("resources", "Links, slides and past papers."), ch("off-topic", "Take a break.")],
        voice: &[ch(DEFAULT_VOICE, ""), ch("study-room", ""), listen("quiet-study", "")],
        notes: &[("Study plan", "# Study plan\n\n## This week\n\n- [ ] \n\n## Exams and deadlines\n\n| What | When |\n| --- | --- |\n|  |  |\n\n## Topics to go over\n\n- \n")],
    },
    SpaceTemplate {
        id: "community",
        title: "Club or community",
        about: "News, events and introductions for a bigger group.",
        example: "Book club",
        text: &[
            ch(DEFAULT_CHANNEL, "Talk about anything."),
            ch("announcements", "News from the people who run this space."),
            ch("introductions", "New here? Tell us about yourself."),
            ch("events", "What is on, and when."),
            ch("off-topic", "Anything that is not about the club."),
        ],
        voice: &[ch(DEFAULT_VOICE, ""), listen("stage", "Talks and events.")],
        notes: &[("Rules", "# Rules\n\n1. Be kind. Treat people as you want them to treat you.\n2. Keep it on topic in each channel.\n3. No spam and no ads.\n4. Ask a moderator if you are not sure.\n")],
    },
    SpaceTemplate {
        id: "team",
        title: "Work or project team",
        about: "Daily check-ins, ideas, and a room for meetings.",
        example: "Project team",
        text: &[ch(DEFAULT_CHANNEL, "Team talk."), ch("standup", "What you did, what you do next, and what blocks you."), ch("ideas", "Big and small."), ch("random", "Anything that is not work.")],
        voice: &[ch(DEFAULT_VOICE, ""), ch("meeting-room", ""), ch("focus", "")],
        notes: &[("Team handbook", "# Team handbook\n\n## Who does what\n\n- \n\n## How we work\n\n- Standup: \n- Meetings: \n\n## Links\n\n- \n")],
    },
    SpaceTemplate {
        id: "creators",
        title: "Creator community",
        about: "A home for your fans: news, their art, and a stage for streams.",
        example: "The fan club",
        text: &[ch(DEFAULT_CHANNEL, "Talk about anything."), ch("announcements", "New videos, streams and news."), media("fan-art", "What you made."), ch("suggestions", "Ideas for what comes next.")],
        voice: &[ch(DEFAULT_VOICE, ""), listen("live", "Streams and Q&A.")],
        notes: &[],
    },
    SpaceTemplate {
        id: "family",
        title: "Family",
        about: "Photos, plans and recipes, with a call for everybody.",
        example: "The family",
        text: &[ch(DEFAULT_CHANNEL, "Family news."), media("photos", "Pictures and videos."), ch("plans", "Birthdays, trips and visits."), ch("recipes", "What we cook.")],
        voice: &[ch(DEFAULT_VOICE, "Family call.")],
        notes: &[],
    },
];

pub fn template(id: &str) -> &'static SpaceTemplate {
    TEMPLATES.iter().find(|t| t.id == id).unwrap_or(&TEMPLATES[0])
}

/// Writes a template into a space this person just made.
pub fn apply_template(chat: &mut RoomChat, template: &SpaceTemplate) {
    for (list, voice) in [(template.text, false), (template.voice, true)] {
        for c in list {
            // An untouched general or lounge stays as it is.
            if c.topic.is_empty() && !c.media_only && !c.no_talking && (c.name == DEFAULT_CHANNEL || c.name == DEFAULT_VOICE) {
                continue;
            }
            let info = ChannelInfo {
                name: c.name.to_string(),
                label: String::new(),
                topic: c.topic.to_string(),
                emoji: String::new(),
                levels: Vec::new(),
                nsfw: false,
                media_only: c.media_only,
                no_talking: c.no_talking,
            };
            chat.set_up_channel(&info, voice);
        }
        if list.len() > 1 {
            chat.order_channels(&list.iter().map(|c| c.name.to_string()).collect::<Vec<_>>(), voice);
        }
    }
    for (title, text) in template.notes {
        chat.save_note(&random_hex(8), Some(title), Some(text), None);
    }
}

// ---- Discord ----

#[derive(Clone, Debug, PartialEq)]
pub struct DiscordChannel {
    pub info: ChannelInfo,
    pub voice: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscordSetup {
    pub name: String,
    /// Member's powers come from @everyone; every other role is a level of its own.
    pub levels: Vec<Level>,
    pub text: Vec<DiscordChannel>,
    pub voice: Vec<DiscordChannel>,
}

/// The code in a Discord template link: discord.new/CODE or discord.com/template/CODE.
pub fn discord_template_code(raw: &str) -> String {
    let re = regex::Regex::new(r"(?i)(?:discord\.new|discord(?:app)?\.com/template)/([A-Za-z0-9]{2,32})").unwrap();
    re.captures(raw.trim()).map(|c| c[1].to_string()).unwrap_or_default()
}

/// Asks Discord for a template, which it gives to anybody who asks.
pub async fn fetch_discord_template(code: &str) -> Result<Value, String> {
    let url = format!("https://discord.com/api/v10/guilds/templates/{code}");
    let client = reqwest::Client::builder().user_agent(concat!("nook-native/", env!("CARGO_PKG_VERSION"))).build().map_err(|e| e.to_string())?;
    let res = client.get(url).send().await.map_err(|_| "Discord did not answer. Try again soon.".to_string())?;
    let status = res.status().as_u16();
    if status == 404 {
        return Err("That template link does not work. Make a new one in Discord and try again.".into());
    }
    if !res.status().is_success() {
        return Err(format!("Discord said no ({status}). Try again soon."));
    }
    res.json().await.map_err(|_| "That is not a Discord server template.".to_string())
}

const VIEW: u128 = 1 << 10;
const SPEAK: u128 = 1 << 21;
const ADMINISTRATOR: u128 = 1 << 3;

fn discord_power(permission: &str) -> u128 {
    match permission {
        "channels" => 1 << 4,
        "pin" => (1 << 13) | (1 << 51),
        "delete" | "relocate" => 1 << 13,
        "remove" => (1 << 1) | (1 << 2),
        "move" => 1 << 24,
        "soundboard" => 1 << 42,
        "levels" => 1 << 28,
        "webhooks" => 1 << 29,
        "space" => 1 << 5,
        _ => 0,
    }
}

const TEXT_TYPES: &[i64] = &[0, 5, 15, 16];
const VOICE_TYPES: &[i64] = &[2, 13];
const CATEGORY: i64 = 4;
const MEDIA: i64 = 16;
const STAGE: i64 = 13;

struct RawRole {
    id: String,
    name: String,
    perms: u128,
    colour: String,
}

struct RawOverwrite {
    id: String,
    allow: u128,
    deny: u128,
}

struct RawChannel {
    id: String,
    kind: i64,
    name: String,
    topic: String,
    position: i64,
    parent: String,
    nsfw: bool,
    overwrites: Vec<RawOverwrite>,
}

fn bits(raw: Option<&Value>) -> u128 {
    match raw {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as u128,
        _ => 0,
    }
}

fn text_of(raw: Option<&Value>) -> String {
    match raw {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn cut(s: &str, most: usize) -> String {
    s.chars().take(most).collect::<String>().trim().to_string()
}

fn can_of(perms: u128) -> Vec<String> {
    PERMISSIONS.iter().filter(|p| perms & ADMINISTRATOR != 0 || perms & discord_power(p.id) != 0).map(|p| p.id.to_string()).collect()
}

/// Discord's own sum for one role in one channel: @everyone, the role, then each one's overwrite.
/// None for an administrator, who may do anything.
fn powers_in(channel: &RawChannel, everyone: &RawRole, role: Option<&RawRole>) -> Option<u128> {
    let mut perms = everyone.perms | role.map(|r| r.perms).unwrap_or(0);
    if perms & ADMINISTRATOR != 0 {
        return None;
    }
    let ids: Vec<&str> = match role {
        Some(r) => vec![everyone.id.as_str(), r.id.as_str()],
        None => vec![everyone.id.as_str()],
    };
    for id in ids {
        if let Some(over) = channel.overwrites.iter().find(|o| o.id == id) {
            perms = (perms & !over.deny) | over.allow;
        }
    }
    Some(perms)
}

fn has(perms: Option<u128>, bit: u128) -> bool {
    perms.is_none_or(|p| p & bit != 0)
}

pub fn setup_from_template(template: &Value) -> Result<DiscordSetup, String> {
    let not_one = || "That is not a Discord server template.".to_string();
    let source = template.get("serialized_source_guild").ok_or_else(not_one)?;
    let (Some(roles), Some(channels)) = (source.get("roles").and_then(Value::as_array), source.get("channels").and_then(Value::as_array)) else { return Err(not_one()) };
    // A template lists its roles lowest first, @everyone at the bottom.
    let roles: Vec<RawRole> = roles
        .iter()
        .map(|r| RawRole {
            id: text_of(r.get("id")),
            name: Some(cut(&text_of(r.get("name")), 24)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Role".into()),
            perms: bits(r.get("permissions")),
            colour: r.get("color").and_then(Value::as_u64).filter(|c| *c > 0 && *c <= 0xffffff).map(|c| format!("#{c:06x}")).unwrap_or_default(),
        })
        .collect();
    let fallback = RawRole { id: "0".into(), name: "@everyone".into(), perms: 0, colour: String::new() };
    let everyone_at = roles.iter().position(|r| r.name == "@everyone").or(if roles.is_empty() { None } else { Some(0) });
    let everyone = everyone_at.map(|i| &roles[i]).unwrap_or(&fallback);
    let ranked: Vec<&RawRole> = roles.iter().enumerate().filter(|(i, _)| Some(*i) != everyone_at).map(|(_, r)| r).collect();

    let mut level_of: HashMap<String, String> = HashMap::new();
    let mut levels = vec![Level { id: MEMBER.into(), name: "Member".into(), colour: String::new(), rank: 0.0, can: can_of(everyone.perms) }];
    for (at, role) in ranked.iter().enumerate() {
        let id = random_hex(4);
        level_of.insert(role.id.clone(), id.clone());
        levels.push(Level { id, name: role.name.clone(), colour: role.colour.clone(), rank: (at + 1) as f64, can: can_of(everyone.perms | role.perms) });
    }
    let keepers: Vec<String> = levels.iter().filter(|l| l.has("channels")).map(|l| l.id.clone()).collect();

    let raw: Vec<RawChannel> = channels
        .iter()
        .map(|c| RawChannel {
            id: text_of(c.get("id")),
            kind: c.get("type").and_then(Value::as_i64).unwrap_or(-1),
            name: text_of(c.get("name")),
            topic: c.get("topic").and_then(Value::as_str).unwrap_or("").to_string(),
            position: c.get("position").and_then(Value::as_i64).unwrap_or(0),
            parent: match c.get("parent_id") {
                None | Some(Value::Null) => String::new(),
                v => text_of(v),
            },
            nsfw: c.get("nsfw").and_then(Value::as_bool).unwrap_or(false),
            overwrites: c
                .get("permission_overwrites")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter(|o| o.get("type").and_then(Value::as_i64).unwrap_or(0) == 0)
                        .map(|o| RawOverwrite { id: text_of(o.get("id")), allow: bits(o.get("allow")), deny: bits(o.get("deny")) })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect();

    // Discord's sidebar: what is in no category first, then each category, each by its position.
    let num = |id: &str| id.parse::<u128>().unwrap_or(0);
    let by_place = |a: &&RawChannel, b: &&RawChannel| a.position.cmp(&b.position).then(num(&a.id).cmp(&num(&b.id)));
    let mut categories: Vec<&RawChannel> = raw.iter().filter(|c| c.kind == CATEGORY).collect();
    categories.sort_by(by_place);
    let groups: Vec<String> = std::iter::once(String::new()).chain(categories.iter().map(|c| c.id.clone())).collect();
    let in_order = |types: &[i64]| -> Vec<&RawChannel> {
        groups
            .iter()
            .flat_map(|g| {
                let mut list: Vec<&RawChannel> = raw.iter().filter(|c| c.parent == *g && types.contains(&c.kind)).collect();
                list.sort_by(by_place);
                list
            })
            .collect()
    };

    // The levels that may see it, or none when everybody may.
    let seen_by = |c: &RawChannel| -> Vec<String> {
        if has(powers_in(c, everyone, None), VIEW) {
            return Vec::new();
        }
        let mut ids: Vec<String> = ranked.iter().filter(|r| has(powers_in(c, everyone, Some(r)), VIEW)).map(|r| level_of[&r.id].clone()).collect();
        // Whoever keeps the channels sees it anyway; with nobody else, it stays kept to them.
        for k in &keepers {
            if !ids.contains(k) {
                ids.push(k.clone());
            }
        }
        if ids.is_empty() {
            vec!["nobody".into()]
        } else {
            ids
        }
    };

    let system = text_of(source.get("system_channel_id"));
    let build = |list: Vec<&RawChannel>, voice: bool| -> Vec<DiscordChannel> {
        let home = if voice { DEFAULT_VOICE } else { DEFAULT_CHANNEL };
        let mut made: Vec<(&RawChannel, DiscordChannel)> = list
            .into_iter()
            .map(|c| {
                let name = Some(clean_channel(&c.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| if voice { "voice".into() } else { "channel".into() });
                let info = ChannelInfo {
                    name,
                    label: cut(&c.name, 32),
                    topic: cut(&c.topic, 140),
                    emoji: String::new(),
                    levels: seen_by(c),
                    nsfw: !voice && c.nsfw,
                    media_only: !voice && c.kind == MEDIA,
                    no_talking: voice && (c.kind == STAGE || !has(powers_in(c, everyone, None), SPEAK)),
                };
                (c, DiscordChannel { info, voice })
            })
            .collect();
        // Nook's own general and lounge are always there and open to all, so an open channel stands
        // in for each: one of that name, else Discord's welcome channel, else the first.
        let open: Vec<usize> = made.iter().enumerate().filter(|(_, m)| m.1.info.levels.is_empty()).map(|(i, _)| i).collect();
        let stand = open
            .iter()
            .copied()
            .find(|&i| made[i].1.info.name == home)
            .or_else(|| if voice { None } else { open.iter().copied().find(|&i| made[i].0.id == system && !system.is_empty()) })
            .or_else(|| open.first().copied());
        let mut taken: HashSet<String> = HashSet::from([home.to_string()]);
        for (i, m) in made.iter_mut().enumerate() {
            if Some(i) == stand {
                m.1.info.name = home.to_string();
                continue;
            }
            let base = m.1.info.name.clone();
            let mut name = base.clone();
            let mut n = 2;
            while taken.contains(&name) {
                let tail = format!("-{n}");
                name = format!("{}{tail}", base.chars().take(24usize.saturating_sub(tail.len())).collect::<String>());
                n += 1;
            }
            taken.insert(name.clone());
            m.1.info.name = name;
        }
        made.into_iter().map(|m| m.1).take(MAX_ORDER).collect()
    };

    Ok(DiscordSetup {
        name: Some(cut(&text_of(source.get("name")), 32)).filter(|n| !n.is_empty()).unwrap_or_else(|| "From Discord".into()),
        levels,
        text: build(in_order(TEXT_TYPES), false),
        voice: build(in_order(VOICE_TYPES), true),
    })
}

/// Writes the setup into a space this person just made. Nook's own Admin and Moderator give way
/// to Discord's roles.
pub fn apply_discord_setup(chat: &mut RoomChat, setup: &DiscordSetup) {
    for id in ["admin", "mod"] {
        chat.drop_level(id);
    }
    for level in &setup.levels {
        chat.set_level(level);
    }
    for c in setup.text.iter().chain(setup.voice.iter()) {
        chat.set_up_channel(&c.info, c.voice);
    }
    if !setup.text.is_empty() {
        chat.order_channels(&setup.text.iter().map(|c| c.info.name.clone()).collect::<Vec<_>>(), false);
    }
    if !setup.voice.is_empty() {
        chat.order_channels(&setup.voice.iter().map(|c| c.info.name.clone()).collect::<Vec<_>>(), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn template_links_give_their_code() {
        assert_eq!(discord_template_code("https://discord.new/abcDEF123"), "abcDEF123");
        assert_eq!(discord_template_code("discord.com/template/XyZ987"), "XyZ987");
        assert_eq!(discord_template_code("https://example.com/x"), "");
    }

    fn sample() -> Value {
        json!({ "serialized_source_guild": {
            "name": "Gamers Club",
            "system_channel_id": 11,
            "roles": [
                { "id": 0, "name": "@everyone", "permissions": "104324673", "color": 0 },
                { "id": 1, "name": "Mods", "permissions": "268435472", "color": 3447003 },
                { "id": 2, "name": "Admin", "permissions": "8", "color": 15158332 }
            ],
            "channels": [
                { "id": 10, "type": 4, "name": "Text Channels", "position": 0, "parent_id": null, "permission_overwrites": [] },
                { "id": 11, "type": 0, "name": "welcome", "position": 0, "parent_id": 10, "topic": "Say hi", "permission_overwrites": [] },
                { "id": 12, "type": 0, "name": "Mod Chat", "position": 1, "parent_id": 10, "permission_overwrites": [
                    { "id": 0, "type": 0, "allow": "0", "deny": "1024" }
                ] },
                { "id": 13, "type": 16, "name": "clips", "position": 2, "parent_id": 10, "nsfw": true, "permission_overwrites": [] },
                { "id": 20, "type": 4, "name": "Voice", "position": 1, "parent_id": null, "permission_overwrites": [] },
                { "id": 21, "type": 2, "name": "General", "position": 0, "parent_id": 20, "permission_overwrites": [] },
                { "id": 22, "type": 13, "name": "Stage", "position": 1, "parent_id": 20, "permission_overwrites": [] }
            ]
        }})
    }

    #[test]
    fn a_discord_template_becomes_a_space() {
        let s = setup_from_template(&sample()).unwrap();
        assert_eq!(s.name, "Gamers Club");
        let names: Vec<&str> = s.levels.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Member", "Mods", "Admin"]);
        let mods = &s.levels[1];
        assert!(mods.has("channels") && mods.has("levels"));
        assert_eq!(mods.colour, "#3498db");
        // An administrator may do everything.
        assert_eq!(s.levels[2].can.len(), PERMISSIONS.len());
        // Discord's welcome channel stands in for general; the hidden one is kept to who may see it.
        let text: Vec<&str> = s.text.iter().map(|c| c.info.name.as_str()).collect();
        assert_eq!(text, ["general", "mod-chat", "clips"]);
        assert_eq!(s.text[0].info.label, "welcome");
        assert_eq!(s.text[0].info.topic, "Say hi");
        let seen = &s.text[1].info.levels;
        assert!(seen.contains(&s.levels[1].id) && seen.contains(&s.levels[2].id) && !seen.contains(&MEMBER.to_string()));
        assert!(s.text[2].info.media_only && s.text[2].info.nsfw);
        let voice: Vec<(&str, bool)> = s.voice.iter().map(|c| (c.info.name.as_str(), c.info.no_talking)).collect();
        assert_eq!(voice, [("lounge", false), ("stage", true)]);
    }

    #[test]
    fn not_a_template_is_said_plainly() {
        assert!(setup_from_template(&json!({ "code": "x" })).is_err());
    }

    #[test]
    fn every_template_is_there() {
        let ids: Vec<&str> = TEMPLATES.iter().map(|t| t.id).collect();
        assert_eq!(ids, ["scratch", "friends", "gaming", "study", "community", "team", "creators", "family"]);
        assert_eq!(template("nope").id, "scratch");
    }
}
