// SPDX-License-Identifier: MIT OR Apache-2.0
//! The player's named conditions as client build 25810808 runs them, where its compiled body
//! tests otherwise than the action list or no list has the name.
//!
//! The build compiles the player's named conditions into its code: 1,278 condition objects in
//! one list (head `DAT_14a327918`), each with the CRC-32 of its lowercase name and a body
//! function. A compiled script registers them (`FUN_1418194e0` walks the list; each object's
//! registrar binds a handle of the script through `FUN_146082360`), and its sequence events and
//! transitions test the bound handle; a name the table does not hold is false
//! (`FUN_146084910`). Observed: the blunderbuss hip shot `FUN_142107500` builds its ranged attack
//! events with the handles `Basic_Hipfire` and `TargetLock_Hipfire` bind. The action list XML
//! table (`FUN_144834680`, filled from the lists by `FUN_144841ec0`) is read only by the Mannequin
//! lookup `FUN_14483a650`; no path from a compiled sequence to it was found (Inferred: none). So
//! the player runs the compiled body.
//!
//! Most compiled bodies test what the XML of the same name tests (each body was run on every
//! answer of its tests and compared with the XML; findings `2026-12-03-cage-engine.md` of the
//! research repository, section 6.11). This table holds the others, each written as action list
//! XML of the game's own test elements ([`Condition::of`] reads it): bodies that test other
//! things, the exits that also take a silenced character, and the blunderbuss shots, which test
//! the compiled target lock ([`Condition::TargetLock`]).

use std::sync::LazyLock;

use super::{Condition, StatusTest, parse_tree, same_condition_name};

/// The compiled bodies that the game's test elements can write, by name (Observed: the body
/// function of each name, run on every answer of its tests).
const COMPILED_XML: [(&str, &str); 16] = [
    // `FUN_14183b8e0`: the ring perk, not the list's `Con_Bonus_300_1`.
    (
        "GRIT_On_Basic_Attacks",
        r#"<IfAbilityActive External="true" AbilityName="Ability_Infix_Ring_GritOnBasic"/>"#,
    ),
    // `FUN_142152540`: the list's gems and runeglass, and the artifact sword's perk.
    (
        "HasTauntGem",
        r#"<And>
            <Or>
                <IfAbilityActive External="true" AbilityName="Global_Gem_ThreatAdd1"/>
                <IfAbilityActive External="true" AbilityName="Global_Gem_ThreatAdd2"/>
                <IfAbilityActive External="true" AbilityName="Global_Gem_ThreatAdd3"/>
                <IfAbilityActive External="true" AbilityName="Global_Gem_ThreatAdd4"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Heal"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Stamina"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Mana"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_Just_ThreatAdd"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Melee"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Ranged"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Fire"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Ice"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Lightning"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Nature"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Void"/>
                <IfAbilityActive External="true" AbilityName="Runeglass_ThreatAdd_Arcane"/>
                <IfAbilityActive External="true" AbilityName="GlobalPerk_Artifact_Set1_Amulet1"/>
                <IfAbilityActive External="true" AbilityName="GlobalPerk_Artifact_Set2_Sword"/>
            </Or>
            <Not><IfInWar CheckPvpWar="true"/></Not>
        </And>"#,
    ),
    // `FUN_141813770`: the mana cost alone; the list also lets the mana-on-hit passive pass.
    (
        "CanAttack_Heavy_FireStaff",
        r#"<IfManaCost ComparisonType="GreaterThanOrEqual" CostID="FireStaff_Heavy" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>"#,
    ),
    (
        "CanAttack_Heavy_LifeStaff",
        r#"<IfManaCost ComparisonType="GreaterThanOrEqual" CostID="LifeStaff_Heavy" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>"#,
    ),
    // The light attack when the heavy one cannot pay: the list also asks that the passive is
    // off; the compiled body does not.
    (
        "CanAttack_Light_FireStaff",
        r#"<Or>
            <And>
                <Not><IfInput InputName="attack_primary"/></Not>
                <Not><IfInput InputName="attack_primary_hold"/></Not>
            </And>
            <And>
                <Or>
                    <IfInput InputName="attack_primary"/>
                    <IfInput InputName="attack_primary_hold"/>
                </Or>
                <IfManaCost ComparisonType="LessThan" CostID="FireStaff_Heavy" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
            </And>
        </Or>"#,
    ),
    (
        "CanAttack_Light_LifeStaff",
        r#"<Or>
            <And>
                <Not><IfInput InputName="attack_primary"/></Not>
                <Not><IfInput InputName="attack_primary_hold"/></Not>
            </And>
            <And>
                <Or>
                    <IfInput InputName="attack_primary"/>
                    <IfInput InputName="attack_primary_hold"/>
                </Or>
                <IfManaCost ComparisonType="LessThan" CostID="LifeStaff_Heavy" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
            </And>
        </Or>"#,
    ),
    // The bow's release shots: not while the rapid fire guard effect is on.
    (
        "Shoot_NoCharge_Bow",
        r#"<And>
            <IfInput InputName="aim_shoot_release"/>
            <Not><IfHasStatusEffect StatusEffect="Bow_RapidFire_SpamPrevention"/></Not>
        </And>"#,
    ),
    (
        "Charge_Release_Bow",
        r#"<And>
            <Or>
                <IfInput InputName="aim_shoot_release"/>
                <Not><IfInput InputName="aim_shoot_depressed"/></Not>
            </Or>
            <Not><IfHasStatusEffect StatusEffect="Bow_RapidFire_SpamPrevention"/></Not>
        </And>"#,
    ),
    // The follow-up attacks: the attack key, or the ability's own key.
    (
        "TriggerSweepStab",
        r#"<And>
            <IfAbilityActive AbilityName="Ability_Spear_Sweep_FollowupAttack"/>
            <Or>
                <IfInput InputName="attack_primary"/>
                <IfActiveAbilityMoveName AbilityName="Ability_Spear_Sweep"/>
            </Or>
        </And>"#,
    ),
    (
        "TriggerRapidStrikesUpgradeAtk",
        r#"<And>
            <IfAbilityActive AbilityName="Upgrade_Hatchet_Torrent_ExtraAtk"/>
            <Or>
                <IfInput InputName="attack_primary"/>
                <IfActiveAbilityMoveName AbilityName="Ability_Hatchet_RagingTorrent"/>
            </Or>
        </And>"#,
    ),
    (
        "CanAttack_Wake",
        r#"<And>
            <Or>
                <IfInput InputName="attack_primary"/>
                <IfActiveAbilityMoveName AbilityName="Ability_Rapier_Aerial_Lunge_Intro"/>
            </Or>
            <IfAbilityActive AbilityName="Rapier_Aerial_Lunge_Mod1"/>
            <IfAbilityActive AbilityName="Rapier_Aerial_Lunge_Mod2"/>
            <IfAbilityActive AbilityName="Rapier_Aerial_Lunge_Mod3"/>
        </And>"#,
    ),
    (
        "CanAttack_Finish",
        r#"<And>
            <IfAbilityActive AbilityName="Ability_Rapier_Flourish"/>
            <Or>
                <IfInput InputName="attack_primary"/>
                <IfActiveAbilityMoveName AbilityName="Ability_Rapier_Flourish"/>
            </Or>
            <Not>
                <And>
                    <IfAbilityActive AbilityName="Rapier_Flourish_Mod1"/>
                    <IfAbilityActive AbilityName="Rapier_Flourish_Mod2"/>
                    <IfAbilityActive AbilityName="Rapier_Flourish_Mod3"/>
                    <IfAbilityActive AbilityName="Rapier_Flourish_Mod4"/>
                </And>
            </Not>
        </And>"#,
    ),
    (
        "CanAttack_Finish_Ultimate",
        r#"<And>
            <IfAbilityActive AbilityName="Ability_Rapier_Flourish"/>
            <Or>
                <IfInput InputName="attack_primary"/>
                <IfActiveAbilityMoveName AbilityName="Ability_Rapier_Flourish"/>
            </Or>
            <IfAbilityActive AbilityName="Rapier_Flourish_Mod1"/>
            <IfAbilityActive AbilityName="Rapier_Flourish_Mod2"/>
            <IfAbilityActive AbilityName="Rapier_Flourish_Mod3"/>
            <IfAbilityActive AbilityName="Rapier_Flourish_Mod4"/>
        </And>"#,
    ),
    // The list's two released keys, and the attack gate of `CanAttack_Heavy` (tool, body size,
    // ground, water, the no-attack effect).
    (
        "Attack_Heavy_NotHeld",
        r#"<And>
            <Not><IfInput InputName="attack_primary"/></Not>
            <Not><IfInput InputName="attack_primary_hold"/></Not>
            <Not><IfMannequinTag TagName="Tool"/></Not>
            <IfCanResizeCharacterController ResizeType="Default"/>
            <Not><HeightToGround ActivationHeight="0.5"/></Not>
            <Not><IfWaterDepth Comparison="GreaterThan" WaterDepth="Shallow"/></Not>
            <Not><IfHasStatusEffect StatusEffect="PreventAttacksAndAbilities"/></Not>
        </And>"#,
    ),
    // `FUN_14182dfe0`: no camera lock, or the lock's check; that check (character method
    // `+0x1458`) is `FUN_14029fa20`, which returns 1 (`mov al, 1; ret`). So it always holds. No
    // list has the name.
    ("Condition_Check_LightsEmbrace_Target_Validity", "<True/>"),
    // `FUN_14182b0e0`: the dagger passive's effect. No list has the name.
    (
        "PassiveUpgrade_Dagger_BasicAttackGrit",
        r#"<IfHasStatusEffect StatusEffect="Status_Dagger_Passive_Grit_BasicAttacks"/>"#,
    ),
];

/// The one compiled body of the penetrating and smoke shot aim exits.
const BOW_AIM_EXIT: &str = r#"<Or>
        <IfInput InputName="Placing_Building"/>
        <IfInput InputName="aim_draw_press"/>
        <IfInput InputName="toggleInventoryWindow"/>
        <IfInput InputName="toggleChatComponent"/>
        <IfInput InputName="toggleGuildComponent"/>
        <IfInput InputName="toggleJournalComponent"/>
        <IfInput InputName="toggleMenuComponent"/>
        <IfInput InputName="toggleMapComponent"/>
        <IfInput InputName="toggleSkillsComponent"/>
        <IsSilenced/>
    </Or>"#;

/// The exits the compiled bodies also take when the character is silenced: each is the list's
/// body with `IsSilenced` added to one `Or` (Observed: each body function, run on every answer
/// of its tests, gives the list's answer or silenced; the lists do not test it).
const SILENCED_EXITS: [(&str, &str); 15] = [
    // `FUN_141837ca0` (one body for both names).
    ("Aim_Exit_Bow_PenetratingShot", BOW_AIM_EXIT),
    // `FUN_141838140`. Unknown: its third input is at input field `+0x26470`; the check paired
    // `block_press_virtual` with field `+0x25e30` in other bodies.
    (
        "Aim_Exit_Bow_RainOfArrows",
        r#"<Or>
            <IfInput InputName="Placing_Building"/>
            <IfInput InputName="aim_draw_press"/>
            <IfInput InputName="block_press_virtual"/>
            <IfInput InputName="toggleInventoryWindow"/>
            <IfInput InputName="toggleChatComponent"/>
            <IfInput InputName="toggleGuildComponent"/>
            <IfInput InputName="toggleJournalComponent"/>
            <IfInput InputName="toggleMenuComponent"/>
            <IfInput InputName="toggleMapComponent"/>
            <IfInput InputName="toggleSkillsComponent"/>
            <IsSilenced/>
        </Or>"#,
    ),
    ("Aim_Exit_Bow_SmokeShot", BOW_AIM_EXIT),
    // `FUN_141838a10`.
    (
        "Aim_Exit_IceMagic_IceStorm",
        r#"<Or>
            <IfInput InputName="Placing_Building"/>
            <IfInput InputName="aim_draw_active_virtual"/>
            <IfInput InputName="block_active_virtual"/>
            <IfInput InputName="toggleInventoryWindow"/>
            <IfInput InputName="toggleChatComponent"/>
            <IfInput InputName="toggleGuildComponent"/>
            <IfInput InputName="toggleJournalComponent"/>
            <IfInput InputName="toggleMenuComponent"/>
            <IfInput InputName="toggleMapComponent"/>
            <IfInput InputName="toggleSkillsComponent"/>
            <IsSilenced/>
        </Or>"#,
    ),
    // `FUN_141838f40`. Unknown: its `aim_draw_release` test reads input field `+0x24ed0`, the
    // field the bow exits read for `aim_draw_press`.
    (
        "Aim_Exit_ShootersStance",
        r#"<Or>
            <And>
                <IfActiveAbilityMoveName AbilityName="Ability_Musket_ShootersStance"/>
                <Not><IfMannequinMarker MarkerName="PreventShooterStanceExit"/></Not>
            </And>
            <IfCooldownTimer AbilityID="Ability_Musket_ShootersStance" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
            <IfInput InputName="aim_draw_release"/>
            <IfInput InputName="Placing_Building"/>
            <IfInput InputName="PlayerActionMapDisabled"/>
            <IfInput InputName="toggleInventoryWindow"/>
            <IfInput InputName="toggleChatComponent"/>
            <IfInput InputName="toggleGuildComponent"/>
            <IfInput InputName="toggleJournalComponent"/>
            <IfInput InputName="toggleMenuComponent"/>
            <IfInput InputName="toggleMapComponent"/>
            <IfInput InputName="toggleSkillsComponent"/>
            <And>
                <Not><IfStackConfigVar StackVar="javelin.enable-ammoless-weapons"/></Not>
                <Or>
                    <And>
                        <IfMannequinTagInItemSlot TagName="Bow" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
                        <Not><IfAmmoTypeInSlot CheckActiveWeaponSlot="false" SlotToCheck="arrow-ammo" CheckIfAmmoAtMax="false" RequiredAmmoCount="1" CheckAmmoType="true" CheckActiveWeaponAmmoType="true"/></Not>
                    </And>
                    <And>
                        <Or>
                            <IfMannequinTagInItemSlot TagName="Rifle" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
                            <IfMannequinTagInItemSlot TagName="Blunderbuss" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
                        </Or>
                        <Not><IfAmmoTypeInSlot CheckActiveWeaponSlot="false" SlotToCheck="cartridge-ammo" CheckIfAmmoAtMax="false" RequiredAmmoCount="1" CheckAmmoType="true" CheckActiveWeaponAmmoType="true"/></Not>
                    </And>
                </Or>
            </And>
            <IsSilenced/>
        </Or>"#,
    ),
    // `FUN_141839390`.
    (
        "Aim_Exit_ShootersStance_Reload",
        r#"<Or>
            <IfCooldownTimer AbilityID="Ability_Musket_ShootersStance" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
            <IsSilenced/>
        </Or>"#,
    ),
    // `FUN_14182d150`.
    (
        "ClawShot_End_InAir",
        r#"<Or>
            <IfHasStatusEffect StatusEffectCategory="Root"/>
            <And>
                <IfHomingDone/>
                <HeightToGround ActivationHeight="2"/>
            </And>
            <And>
                <IfVelocity VelocitySource="OutputVelocity" CheckYVelocity="false" CheckZVelocity="true" ZVelocity="5" ZComparisonType="GreaterThan"/>
                <HeightToGround ActivationHeight="3"/>
            </And>
            <And>
                <IfVelocity VelocitySource="OutputVelocity" CheckYVelocity="false" CheckZVelocity="true" ZVelocity="0" ZComparisonType="GreaterThanOrEqual"/>
                <HeightToGround ActivationHeight="3"/>
                <IfMannequinMarker MarkerName="AllowClawShotExit"/>
            </And>
            <And>
                <IfVelocity VelocitySource="OutputVelocity" CheckYVelocity="false" CheckZVelocity="true" ZVelocity="0" ZComparisonType="GreaterThanOrEqual"/>
                <HeightToGround ActivationHeight="10"/>
            </And>
            <IfWaterDepth Comparison="GreaterThan" WaterDepth="Shallow"/>
            <IsSilenced/>
        </Or>"#,
    ),
    // `FUN_141836c00`.
    (
        "FireStaff_FlameThrower_Exit",
        r#"<And>
            <IfMannequinTag TagName="Fire"/>
            <Or>
                <IfInput InputName="Placing_Building"/>
                <IfActiveAbilityMoveName AbilityName="Ability_Firestaff_FlameThrower"/>
                <IfInput InputName="aim_draw_active_virtual"/>
                <IfInput InputName="block_active_virtual"/>
                <IfInput InputName="PlayerActionMapDisabled"/>
                <IfInput InputName="toggleInventoryWindow"/>
                <IfInput InputName="toggleChatComponent"/>
                <IfInput InputName="toggleGuildComponent"/>
                <IfInput InputName="toggleJournalComponent"/>
                <IfInput InputName="toggleMenuComponent"/>
                <IfInput InputName="toggleMapComponent"/>
                <IfInput InputName="toggleSkillsComponent"/>
                <IsSilenced/>
            </Or>
        </And>"#,
    ),
    // `FUN_14183e690`.
    (
        "IceMagic_Heavy_Exit",
        r#"<And>
            <Or>
                <IfInput InputName="Placing_Building"/>
                <IfInput InputName="aim_draw_press"/>
                <IfInput InputName="aim_draw_release"/>
                <IfInput InputName="aim_draw"/>
                <IfInput InputName="block"/>
                <IfInput InputName="block_depressed"/>
                <IfInput InputName="toggleInventoryWindow"/>
                <IfInput InputName="toggleChatComponent"/>
                <IfInput InputName="toggleGuildComponent"/>
                <IfInput InputName="toggleJournalComponent"/>
                <IfInput InputName="toggleMenuComponent"/>
                <IfInput InputName="toggleMapComponent"/>
                <IfInput InputName="toggleSkillsComponent"/>
                <And>
                    <IfActiveAbilityMoveName AbilityName="IceMagic_WindChill"/>
                    <IfMannequinMarker MarkerName="CanDodgeCancel"/>
                </And>
                <IsSilenced/>
            </Or>
        </And>"#,
    ),
    // `FUN_14180e4d0`.
    (
        "Magic_Aim_Exit",
        r#"<And>
            <Or>
                <IfInput InputName="Placing_Building"/>
                <IfInput InputName="attack_blockbreaker"/>
                <IfInput InputName="Q_Ability_Virtual"/>
                <IfInput InputName="R_Ability_Virtual"/>
                <IfInput InputName="aim_draw_active_virtual"/>
                <IfInput InputName="block_active_virtual"/>
                <IfInput InputName="toggleInventoryWindow"/>
                <IfInput InputName="toggleChatComponent"/>
                <IfInput InputName="toggleGuildComponent"/>
                <IfInput InputName="toggleJournalComponent"/>
                <IfInput InputName="toggleMenuComponent"/>
                <IfInput InputName="toggleMapComponent"/>
                <IfInput InputName="toggleSkillsComponent"/>
                <IsSilenced/>
            </Or>
        </And>"#,
    ),
    // `FUN_14180e7e0`.
    (
        "Magic_Channel_Interrupted",
        r#"<And>
            <Or>
                <And>
                    <IfMannequinTag TagName="MagicStaff"/>
                    <Or>
                        <IfInput InputName="aim_draw"/>
                        <IfInput InputName="aim_draw_press"/>
                        <IfInput InputName="block"/>
                        <IfInput InputName="block_depressed"/>
                        <IsSilenced/>
                    </Or>
                    <Or>
                        <And>
                            <IfMannequinTag TagName="Heal"/>
                            <Not><IfMannequinMarker MarkerName="BlockDisabled"/></Not>
                        </And>
                        <IfMannequinTag TagName="fire"/>
                    </Or>
                </And>
                <ActionConditionSpellSpawnLocationState Value="RaycastFailed"/>
            </Or>
        </And>"#,
    ),
    // `FUN_14180f9d0`.
    (
        "Magic_Exit",
        r#"<And>
            <Or>
                <IfMannequinTag TagName="MagicGauntlet"/>
                <IfMannequinTag TagName="MagicStaff"/>
            </Or>
            <Or>
                <IfInput InputName="aim_draw_release_virtual"/>
                <Not><IfInput InputName="aim_draw_active_virtual"/></Not>
                <IfInput InputName="Placing_Building"/>
                <IsSilenced/>
            </Or>
        </And>"#,
    ),
    // `FUN_14180fd20`.
    (
        "Magic_Staff_Aim_Exit",
        r#"<And>
            <IfMannequinTag TagName="MagicStaff"/>
            <Or>
                <IfInput InputName="Placing_Building"/>
                <IfInput InputName="aim_draw_active_virtual"/>
                <IfInput InputName="block_active_virtual"/>
                <IfInput InputName="PlayerActionMapDisabled"/>
                <IfInput InputName="toggleInventoryWindow"/>
                <IfInput InputName="toggleChatComponent"/>
                <IfInput InputName="toggleGuildComponent"/>
                <IfInput InputName="toggleJournalComponent"/>
                <IfInput InputName="toggleMenuComponent"/>
                <IfInput InputName="toggleMapComponent"/>
                <IfInput InputName="toggleSkillsComponent"/>
                <IsSilenced/>
            </Or>
        </And>"#,
    ),
    // `FUN_141820eb0`.
    (
        "Spear_Throw_Exit",
        r#"<Or>
            <IfInput InputName="Placing_Building"/>
            <IfInput InputName="toggleInventoryWindow"/>
            <IfInput InputName="toggleChatComponent"/>
            <IfInput InputName="toggleGuildComponent"/>
            <IfInput InputName="toggleJournalComponent"/>
            <IfInput InputName="toggleMenuComponent"/>
            <IfInput InputName="toggleMapComponent"/>
            <IfInput InputName="toggleSkillsComponent"/>
            <Not><IfItemInSlot SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON" RequireSlotValid="true" RequireSlotActive="false"/></Not>
            <IfCooldownTimer AbilityID="Ability_Spear_Javelin" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
            <IfInput InputName="block_active_virtual"/>
            <IfInput InputName="block_depressed"/>
            <IfInput InputName="aim_draw_press"/>
            <IfInput InputName="aim_draw_release"/>
            <IfInput InputName="aim_draw_active_virtual"/>
            <IfInput InputName="PlayerActionMapDisabled"/>
            <IsSilenced/>
        </Or>"#,
    ),
    // `FUN_141822540`.
    (
        "StickyBomb_Exit",
        r#"<Or>
            <IfCooldownTimer AbilityID="Ability_Musket_StickyBomb" SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON"/>
            <IfInput InputName="Placing_Building"/>
            <IfInput InputName="aim_draw_release_virtual"/>
            <IfInput InputName="toggleInventoryWindow"/>
            <IfInput InputName="toggleChatComponent"/>
            <IfInput InputName="toggleGuildComponent"/>
            <IfInput InputName="toggleJournalComponent"/>
            <IfInput InputName="toggleMenuComponent"/>
            <IfInput InputName="toggleMapComponent"/>
            <IfInput InputName="toggleSkillsComponent"/>
            <Not><IfItemInSlot SlotToCheckAlias="ACTIVE_MAIN_HAND_WEAPON" RequireSlotValid="true" RequireSlotActive="false"/></Not>
            <IsSilenced/>
        </Or>"#,
    ),
];

/// The blunderbuss's Nine-shot effect (`Blunderbuss_Nine`, CRC `0x112a44ac`).
const BLUNDERBUSS_NINE: &str = "Blunderbuss_Nine";
/// The aim tag (the compiled script's tag 3).
const AIM_DOWN_SIGHTS: &str = "AimDownSights";

/// A blunderbuss shot condition: which of its three tests are on (each off one is a `Not`).
struct Shot {
    name: &'static str,
    nine: bool,
    sights: bool,
    lock: bool,
}

/// The blunderbuss shot conditions (Observed: their body functions, `FUN_14183df70`,
/// `FUN_14183e740`, `FUN_14183e3d0`, `FUN_14183f200`, `FUN_14183f890` and the others of the
/// family): the Nine-shot effect, the aim tag and the compiled target lock, each on or off. The
/// lists write the first two tests of `Basic_*` and `Unload_*` and have no `*_TargetLock_*`.
const BLUNDERBUSS_SHOTS: [Shot; 8] = [
    Shot {
        name: "Blunderbuss_Basic_Hipfire",
        nine: false,
        sights: false,
        lock: false,
    },
    Shot {
        name: "Blunderbuss_Basic_ADS",
        nine: false,
        sights: true,
        lock: false,
    },
    Shot {
        name: "Blunderbuss_TargetLock_Hipfire",
        nine: false,
        sights: false,
        lock: true,
    },
    Shot {
        name: "Blunderbuss_TargetLock_ADS",
        nine: false,
        sights: true,
        lock: true,
    },
    Shot {
        name: "Blunderbuss_Unload_Hipfire",
        nine: true,
        sights: false,
        lock: false,
    },
    Shot {
        name: "Blunderbuss_Unload_ADS",
        nine: true,
        sights: true,
        lock: false,
    },
    Shot {
        name: "Blunderbuss_Unload_TargetLock_Hipfire",
        nine: true,
        sights: false,
        lock: true,
    },
    Shot {
        name: "Blunderbuss_Unload_TargetLock_ADS",
        nine: true,
        sights: true,
        lock: true,
    },
];

impl Shot {
    fn condition(&self) -> Condition {
        let test = |on: bool, test: Condition| {
            if on {
                test
            } else {
                Condition::Not(Box::new(test))
            }
        };
        Condition::All(vec![
            test(
                self.nine,
                Condition::StatusEffect(StatusTest {
                    effect: Some(BLUNDERBUSS_NINE.to_owned()),
                    category: None,
                    stack: None,
                    owned_only: false,
                    predicted: false,
                }),
            ),
            test(self.sights, Condition::Tag(AIM_DOWN_SIGHTS.to_owned())),
            test(self.lock, Condition::TargetLock),
        ])
    }
}

/// The table: every compiled body this module holds, by name.
static COMPILED: LazyLock<Vec<(&'static str, Condition)>> = LazyLock::new(|| {
    COMPILED_XML
        .iter()
        .chain(&SILENCED_EXITS)
        .map(|(name, xml)| {
            let root = parse_tree(xml).expect("a compiled condition is well-formed XML");
            (*name, Condition::of(&root))
        })
        .chain(
            BLUNDERBUSS_SHOTS
                .iter()
                .map(|shot| (shot.name, shot.condition())),
        )
        .collect()
});

/// The compiled body of named condition `name` (any case, [`same_condition_name`]) where it
/// tests otherwise than the player's lists or no list has it; `None` where the list's own body is
/// the one the client runs, or the client has no body for the name.
pub(super) fn condition(name: &str) -> Option<&'static Condition> {
    COMPILED
        .iter()
        .find(|(own, _)| same_condition_name(own, name))
        .map(|(_, condition)| condition)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mannequin::{CageState, CageWorld, EngineTest};

    /// A character with a camera lock on a target, and the given tags.
    struct Locked<'a>(CageState<'a>);

    impl CageWorld for Locked<'_> {
        fn tag(&self, tag: &str) -> bool {
            self.0.tag(tag)
        }

        fn marker(&self, marker: &str) -> bool {
            self.0.marker(marker)
        }

        fn input(&self, input: &str) -> bool {
            self.0.input(input)
        }

        fn target_lock(&self) -> bool {
            true
        }
    }

    #[test]
    fn every_entry_parses_and_names_are_unique() {
        assert_eq!(
            COMPILED.len(),
            COMPILED_XML.len() + SILENCED_EXITS.len() + BLUNDERBUSS_SHOTS.len()
        );
        for (index, (name, _)) in COMPILED.iter().enumerate() {
            assert!(
                COMPILED[..index]
                    .iter()
                    .all(|(own, _)| !same_condition_name(own, name)),
                "{name} twice"
            );
        }
    }

    #[test]
    fn lookup_ignores_case_and_misses_names_without_a_compiled_body() {
        assert_eq!(
            condition("grit_on_basic_attacks"),
            Some(&Condition::AbilityActive(
                "Ability_Infix_Ring_GritOnBasic".to_owned()
            ))
        );
        assert_eq!(condition("CanAttack_Primary"), None);
    }

    #[test]
    fn a_hip_shot_without_the_lock_plays_the_basic_spread_and_with_it_the_lock_spread() {
        let hip = CageState::default();
        let basic = condition("Blunderbuss_Basic_Hipfire").expect("basic");
        let locked = condition("Blunderbuss_TargetLock_Hipfire").expect("lock");
        assert!(basic.holds_in(&hip));
        assert!(!locked.holds_in(&hip));
        assert!(!basic.holds_in(&Locked(hip)));
        assert!(locked.holds_in(&Locked(hip)));
        // Aimed: only the aimed shots.
        let tags = [AIM_DOWN_SIGHTS];
        let aimed = CageState {
            tags: &tags,
            ..CageState::default()
        };
        assert!(!basic.holds_in(&aimed));
        assert!(
            condition("Blunderbuss_Basic_ADS")
                .expect("ads")
                .holds_in(&aimed)
        );
        assert!(
            condition("Blunderbuss_TargetLock_ADS")
                .expect("ads lock")
                .holds_in(&Locked(aimed))
        );
    }

    #[test]
    fn the_staff_heavy_attack_asks_only_the_mana_cost() {
        assert_eq!(
            condition("CanAttack_Heavy_FireStaff"),
            Some(&Condition::ManaCost {
                cost: "FireStaff_Heavy".to_owned(),
                compare: crate::mannequin::ManaCompare::AtLeast,
            })
        );
    }

    /// A silenced character with the given tags, markers and inputs.
    struct Silenced<'a>(CageState<'a>);

    /// The silence test element.
    const SILENCED_TEST: &str = "IsSilenced";

    impl CageWorld for Silenced<'_> {
        fn tag(&self, tag: &str) -> bool {
            self.0.tag(tag)
        }

        fn marker(&self, marker: &str) -> bool {
            self.0.marker(marker)
        }

        fn input(&self, input: &str) -> bool {
            self.0.input(input)
        }

        fn other(&self, test: &EngineTest) -> bool {
            test.name == SILENCED_TEST
        }
    }

    #[test]
    fn a_silenced_character_leaves_the_aim_and_the_magic_stance() {
        let still = CageState::default();
        let exit = condition("Aim_Exit_Bow_PenetratingShot").expect("bow exit");
        assert!(!exit.holds_in(&still));
        assert!(exit.holds_in(&Silenced(still)));
        assert_eq!(condition("Aim_Exit_Bow_SmokeShot"), Some(exit));
        // The magic exit asks the weapon tag first; silence stands for the released keys.
        let magic = condition("Magic_Exit").expect("magic exit");
        assert!(!magic.holds_in(&Silenced(still)), "no magic weapon");
        let tags = ["MagicStaff"];
        let held = ["aim_draw_active_virtual"];
        let aiming = CageState {
            tags: &tags,
            inputs: &held,
            ..CageState::default()
        };
        assert!(!magic.holds_in(&aiming));
        assert!(magic.holds_in(&Silenced(aiming)));
        let silence_element = format!("<{SILENCED_TEST}/>");
        for (name, xml) in SILENCED_EXITS {
            assert_eq!(
                xml.matches(&silence_element).count(),
                1,
                "{name} tests silence once"
            );
        }
    }

    #[test]
    fn lights_embrace_target_check_always_holds() {
        assert!(
            condition("Condition_Check_LightsEmbrace_Target_Validity")
                .expect("light's embrace")
                .holds(&[], &[])
        );
    }
}
