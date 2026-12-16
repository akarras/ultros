//! Only code review can unlock unattended traffic. A release identifier is
//! also stored with each study, so old rules cannot wake up on a new approval.
use super::super::{Rollout, analysis};
use axum::http::{HeaderMap, header};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use ultros_db::topcoat::Control;
use uuid::Uuid;

/// Keep this empty until **all** supported workflows have passed parity review.
/// No environment variable, console command, cookie or timer can set it.
pub(crate) const PARITY_RELEASE: Option<&str> = None;

pub(super) fn tools() -> impl Iterator<Item = (&'static str, &'static str)> {
    [
        ("item", "Item pages"),
        ("explorer", "Item Explorer"),
        ("lists", "Lists"),
        ("home", "Home"),
        ("retainers", "Retainers"),
    ]
    .into_iter()
    .chain(analysis::TOOLS)
}

fn analyzer(name: &str) -> Option<&'static str> {
    analysis::TOOLS
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(tool, _)| *tool)
}

/// A deliberately smaller allowlist than the server renderer. Editors,
/// invitations, plugin pairing, settings, accounts and arbitrary prefixes
/// must never become enrollment points by virtue of sharing a screen label.
pub(super) fn document(path: &str) -> Option<&'static str> {
    let mut parts = path.strip_prefix('/')?.trim_end_matches('/').split('/');
    let first = parts.next()?;
    let second = parts.next();
    let third = parts.next();
    if parts.next().is_some() || path.contains("//") {
        return None;
    }
    let id = |v: &str| v.parse::<i32>().is_ok_and(|i| i > 0);
    match (first, second, third) {
        ("item", Some(item), None) | ("item", Some(_), Some(item)) if id(item) => Some("item"),
        ("items", None, None) | ("items", Some("category"), Some(_)) => Some("explorer"),
        ("list", None, None) => Some("lists"),
        ("list", Some(list), None) if id(list) => Some("lists"),
        ("retainers", None | Some("listings" | "undercuts"), None) => Some("retainers"),
        ("retainers", Some("listings"), Some(retainer)) if id(retainer) => Some("retainers"),
        ("", None, None) => Some("home"),
        (other, _, None) => analyzer(other),
        _ => None,
    }
}

/// Read the exact, raw Labs preference. A corrupt or repeated value is a
/// Classic preference, not an unassigned browser. Handle split HTTP/2 fields.
pub(crate) fn preference(headers: &HeaderMap) -> Option<bool> {
    let mut choice = None;
    for field in headers.get_all(header::COOKIE) {
        let Ok(line) = field.to_str() else {
            return Some(false);
        };
        for part in line.split(';').map(str::trim) {
            if part.split('=').next().map(str::trim) == Some("TOPCOAT") {
                if choice.is_some() {
                    return Some(false);
                }
                choice = Some(part == "TOPCOAT=1");
            }
        }
    }
    choice
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Rollout,
    Aa,
    Ab,
}

/// Fix the A/B planner inputs before assigning anyone. Integers keep the
/// dashboard, fixed-window evaluation and persisted values in agreement.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sizing {
    pub baseline_tenths: u16,
    pub gain_tenths: u16,
}

impl Sizing {
    fn valid(self) -> bool {
        self.baseline_tenths > 0
            && self.gain_tenths > 0
            && self.baseline_tenths.saturating_add(self.gain_tenths) < 1000
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    pub tool: String,
    pub study: String,
    pub release: String,
    pub mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sizing: Option<Sizing>,
    pub percent: u8,
    pub start: i64,
    pub end: i64,
    pub stopped: bool,
}

impl Rule {
    fn valid(&self) -> bool {
        tools().any(|(tool, _)| tool == self.tool)
            && (1..=100).contains(&self.percent)
            && match self.mode {
                Mode::Ab => self.sizing.is_some_and(Sizing::valid),
                Mode::Aa | Mode::Rollout => self.sizing.is_none(),
            }
            && Uuid::try_parse(&self.study).is_ok()
            && !self.release.is_empty()
            && self.end > self.start
            && self.end.saturating_sub(self.start) <= 28 * 86_400
    }

    pub fn active(&self, gate: Gate, now: i64) -> bool {
        gate.can_start()
            && gate.release == Some(self.release.as_str())
            && !self.stopped
            && self.start <= now
            && now < self.end
    }

    /// Leave the last two minutes of a fixed study for first-visit reports.
    /// Existing tickets still work until the exact planned end.
    pub fn accepts_new(&self, now: i64) -> bool {
        self.mode == Mode::Rollout || self.end.saturating_sub(now) > 120
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Gate {
    pub host: Rollout,
    pub release: Option<&'static str>,
}

impl Gate {
    pub fn configured() -> Self {
        Self {
            host: Rollout::configured(),
            release: PARITY_RELEASE,
        }
    }

    pub fn can_start(self) -> bool {
        self.host == Rollout::Cookie && self.release.is_some_and(|id| !id.is_empty())
    }
}

#[derive(Debug, Default, Clone, Serialize)]
pub(super) struct Plan {
    pub revision: i64,
    pub rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Edit {
    Start {
        tool: String,
        mode: Mode,
        sizing: Option<Sizing>,
        percent: u8,
        days: u8,
    },
    Resize {
        tool: String,
        percent: u8,
    },
    Stop {
        tool: String,
    },
    StopAll,
}

impl TryFrom<Control> for Plan {
    type Error = &'static str;

    fn try_from(raw: Control) -> Result<Self, Self::Error> {
        let rules: Vec<Rule> = serde_json::from_value(raw.rules).map_err(|_| "Invalid rules")?;
        let mut seen = HashSet::new();
        let mut studies = HashSet::new();
        if rules
            .iter()
            .any(|r| !r.valid() || !seen.insert(&r.tool) || !studies.insert(&r.study))
        {
            return Err("Invalid or duplicate rollout rules");
        }
        Ok(Self {
            revision: raw.revision,
            rules,
        })
    }
}

impl Plan {
    pub fn active(&self, tool: &str, gate: Gate, now: i64) -> Option<&Rule> {
        self.rules
            .iter()
            .find(|rule| rule.tool == tool && rule.active(gate, now))
    }

    /// Manual changes only. An A/A or A/B study cannot be resized, extended
    /// or converted in place. A fresh start always gets a new randomization.
    pub fn edit(&mut self, edit: Edit, gate: Gate, now: i64) -> Result<(), &'static str> {
        match edit {
            Edit::StopAll => self.rules.iter_mut().for_each(|r| r.stopped = true),
            Edit::Stop { tool } => {
                let rule = self
                    .rules
                    .iter_mut()
                    .find(|r| r.tool == tool)
                    .ok_or("Unknown study")?;
                rule.stopped = true;
            }
            _ if !gate.can_start() => return Err("Enrollment is locked"),
            Edit::Start {
                tool,
                mode,
                sizing,
                percent,
                days,
            } => {
                // During a rolling update the other replica may still be
                // serving a different release. Retire its plan explicitly.
                if self
                    .rules
                    .iter()
                    .any(|r| r.tool == tool && !r.stopped && r.end > now)
                {
                    return Err("Stop the existing study first");
                }
                let rule = Rule {
                    tool,
                    mode,
                    sizing,
                    percent,
                    start: now,
                    end: now + i64::from(days) * 86_400,
                    release: gate.release.ok_or("Parity is pending")?.into(),
                    study: Uuid::new_v4().to_string(),
                    stopped: false,
                };
                if !rule.valid() {
                    return Err(
                        "Check the tool, 1–100% coverage, 1–28 days and A/B sample assumptions",
                    );
                }
                self.rules.retain(|old| old.tool != rule.tool);
                self.rules.push(rule);
            }
            Edit::Resize { tool, percent } => {
                let rule = self
                    .rules
                    .iter_mut()
                    .find(|r| r.tool == tool && r.active(gate, now))
                    .ok_or("No active rollout")?;
                if rule.mode != Mode::Rollout || !(1..=100).contains(&percent) {
                    return Err("Only an active percentage rollout can be resized");
                }
                rule.percent = percent;
            }
        }
        Ok(())
    }
}
