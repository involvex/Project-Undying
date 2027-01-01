// SPDX-License-Identifier: AGPL-3.0-or-later
//! The words of the sim's answers to GM chat commands: the system lines a game master gets back
//! for a command it typed in chat. The sim writes them; a client that sends the commands reads
//! them.

/// The answer to a command the sim carried out.
pub const DONE: &str = "Done.";
/// The answer when `!faction` changed nothing (the player has that faction, or it cannot join).
pub const FACTION_UNCHANGED: &str = "The player keeps its faction.";
/// The answer to `!company` when the game master is in a company already ([`company_made`]).
pub const COMPANY_IN_COMPANY: &str = "You are in a company already.";
/// The answer to `!company` when another company has the name.
pub const COMPANY_NAME_TAKEN: &str = "Another company has that name.";
/// The first word of each `!sheet` line.
pub const SHEET_LINE: &str = "sheet";
/// The second word of the `!sheet` line of the spent attribute points.
pub const SHEET_ATTRIBUTES: &str = "attributes";
/// The second word of the `!sheet` line of the assigned weapon points.
pub const SHEET_POINTS: &str = "points";
/// The second word of the `!sheet` line of the stored items, the last line.
pub const SHEET_STORAGE: &str = "storage";

/// The answer to `!company` when the social service made company `name`.
pub fn company_made(name: &str) -> String {
    format!(
        "Company {name} made; you are its governor. Give it a territory: !owner <territory id> {name}"
    )
}

/// The head of the first answer line to `!unlock <id>`: the line starts with it.
pub fn unlock_head(id: &str) -> String {
    format!("unlock {id}:")
}
