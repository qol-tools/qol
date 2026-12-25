use anyhow::Result;
use x11rb::protocol::xkb::{
    ConnectionExt as _, GetMapMap, GetMapReply, KTSetMapEntry, KeyType, MapPart, SetKeyType,
    SetMapAux, SetMapFlags, VMod,
};

use super::Display;

pub(super) fn share(display: &Display, keyboard: u16, added: u16) -> Result<()> {
    let parts = MapPart::KEY_TYPES
        | MapPart::KEY_SYMS
        | MapPart::MODIFIER_MAP
        | MapPart::VIRTUAL_MODS
        | MapPart::VIRTUAL_MOD_MAP;
    let layout = display
        .conn
        .xkb_get_map(
            keyboard,
            parts,
            MapPart::default(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            VMod::default(),
            0,
            0,
            0,
            0,
            0,
            0,
        )?
        .reply()?;
    for values in aligned_requests(&layout.map) {
        set(display, added, &layout, &values)?;
    }
    Ok(())
}

fn aligned_requests(map: &GetMapMap) -> [SetMapAux; 2] {
    let types = map.types_rtrn.as_ref();
    let modifiers = map.vmods_rtrn.as_ref();
    let keys = SetMapAux::new()
        .types(types.map(|types| types.iter().map(settable).collect::<Vec<_>>()))
        .syms(map.syms_rtrn.clone())
        .vmods(modifiers.map(|all| {
            all.iter()
                .map(|&one| u16::from(one) as u8)
                .collect::<Vec<_>>()
        }))
        .modmap(map.modmap_rtrn.clone());
    [keys, SetMapAux::new().vmodmap(map.vmodmap_rtrn.clone())]
}

fn settable(kind: &KeyType) -> SetKeyType {
    let entries = kind.map.iter().map(|entry| KTSetMapEntry {
        level: entry.level,
        real_mods: entry.mods_mods,
        virtual_mods: entry.mods_vmods,
    });
    let preserved = kind.preserve.iter().map(|kept| KTSetMapEntry {
        level: u16::from(kept.mask) as u8,
        real_mods: kept.real_mods,
        virtual_mods: kept.vmods,
    });
    SetKeyType {
        mask: kind.mods_mask,
        real_mods: kind.mods_mods,
        virtual_mods: kind.mods_vmods,
        num_levels: kind.num_levels,
        preserve: kind.has_preserve,
        entries: entries.collect(),
        preserve_entries: preserved.collect(),
    }
}

fn flags_for(values: &SetMapAux) -> SetMapFlags {
    if values.types.is_some() {
        return SetMapFlags::RESIZE_TYPES | SetMapFlags::RECOMPUTE_ACTIONS;
    }
    SetMapFlags::RECOMPUTE_ACTIONS
}

fn set(display: &Display, keyboard: u16, layout: &GetMapReply, values: &SetMapAux) -> Result<()> {
    display
        .conn
        .xkb_set_map(
            keyboard,
            flags_for(values),
            layout.min_key_code,
            layout.max_key_code,
            layout.first_type,
            layout.n_types,
            layout.first_key_sym,
            layout.n_key_syms,
            layout.total_syms,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            layout.first_mod_map_key,
            layout.n_mod_map_keys,
            layout.total_mod_map_keys,
            layout.first_v_mod_map_key,
            layout.n_v_mod_map_keys,
            layout.total_v_mod_map_keys,
            layout.virtual_mods,
            values,
        )?
        .check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xkb::{KTMapEntry, KeyModMap, KeyVModMap, ModDef};
    use x11rb::protocol::xproto::ModMask;

    #[test]
    fn a_key_type_keeps_its_levels_and_the_modifiers_it_passes_on() {
        let kind = KeyType {
            mods_mask: ModMask::SHIFT | ModMask::M5,
            mods_mods: ModMask::SHIFT,
            mods_vmods: VMod::from(4u16),
            num_levels: 4,
            has_preserve: true,
            map: vec![KTMapEntry {
                active: true,
                mods_mask: ModMask::M5,
                level: 2,
                mods_mods: ModMask::from(0u8),
                mods_vmods: VMod::from(4u16),
            }],
            preserve: vec![ModDef {
                mask: ModMask::M5,
                real_mods: ModMask::from(0u8),
                vmods: VMod::from(4u16),
            }],
        };
        let set = settable(&kind);
        assert_eq!((set.num_levels, set.preserve), (4, true));
        assert_eq!(u16::from(set.mask), 0x81);
        assert_eq!(
            (set.entries[0].level, u16::from(set.entries[0].virtual_mods)),
            (2, 4)
        );
        assert_eq!(set.preserve_entries[0].level, 0x80);
    }

    #[test]
    fn an_odd_modifier_list_ends_its_request_and_only_types_resize() {
        let map = GetMapMap {
            types_rtrn: Some(Vec::new()),
            modmap_rtrn: Some(vec![KeyModMap::default()]),
            vmodmap_rtrn: Some(vec![KeyVModMap::default()]),
            ..Default::default()
        };
        let [keys, virtual_keys] = aligned_requests(&map);
        assert!(keys.modmap.is_some() && keys.vmodmap.is_none());
        assert!(virtual_keys.modmap.is_none() && virtual_keys.vmodmap.is_some());
        assert_eq!(u16::from(flags_for(&keys)), 3);
        assert_eq!(u16::from(flags_for(&virtual_keys)), 2);
    }
}
