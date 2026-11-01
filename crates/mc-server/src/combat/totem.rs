//! vanilla `LivingEntity.checkTotemDeathProtection` (`death_protection` component: totem of
//! undying) for mobs and players.
//!
//! OWNERSHIP: agent A (combat).

use super::items::{self, ConsumeEffect, Slot};
use crate::entity::EntityBase;
use crate::entity::damage::{DamageSource, tag};
use crate::game::ctx::Ctx;

/// Mobs: a totem in either hand saves them.
pub fn check_totem_mob(_ctx: &mut Ctx, e: &mut EntityBase, src: &DamageSource) -> bool {
    if src.is(tag::BYPASSES_INVULNERABILITY) {
        return false;
    }
    let kind = e.kind;
    let Some(st) = e.living.as_deref_mut() else { return false };
    for slot in [Slot::MainHand, Slot::OffHand] {
        if let Some(effects) = items::death_protection(&st.equipment[slot as usize]) {
            st.equipment[slot as usize].shrink(1);
            apply(st, kind, &effects);
            e.set_health(1.0);
            super::packets::broadcast_entity_event(e, 35);
            return true;
        }
    }
    false
}

/// vanilla DeathProtection.applyEffects (ConsumeEffect list)
pub fn apply(st: &mut crate::entity::living::LivingState, kind: mc_data::EntityKind, effects: &[ConsumeEffect]) -> Vec<u8> {
    let mut removed = Vec::new();
    for e in effects {
        match e {
            ConsumeEffect::ClearAllEffects => removed.extend(st.remove_all_effects()),
            ConsumeEffect::ApplyEffects { effects, probability } => {
                if st.random.next_float() < *probability {
                    for x in effects {
                        st.add_effect(kind, x.clone());
                    }
                }
            }
            ConsumeEffect::RemoveEffects(ids) => {
                for id in ids {
                    if st.remove_effect(*id) {
                        removed.push(*id);
                    }
                }
            }
            ConsumeEffect::Unsupported(t) => tracing::debug!("unimplemented: consume effect {t}"),
        }
    }
    removed
}
