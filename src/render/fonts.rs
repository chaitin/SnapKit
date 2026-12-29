use crate::editor::{Selection, Tool};
use ab_glyph::{Font, FontRef};
use egui::{Context, FontData, FontDefinitions, FontFamily, FontId};
use fontdb::{Database, FaceInfo, Language, Style};

const CJK: &[&str] = &[
    "Microsoft YaHei",
    "Microsoft YaHei UI",
    "微软雅黑",
    "PingFang SC",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
    "SimHei",
    "黑体",
    "WenQuanYi Micro Hei",
    "Droid Sans Fallback",
    "Heiti SC",
    "DengXian",
    "SimSun",
    "Microsoft JhengHei",
];
const LATIN: &[&str] = &[
    "Segoe UI",
    "Helvetica Neue",
    "Noto Sans",
    "Arial",
    "Liberation Sans",
    "DejaVu Sans",
];

fn family(bold: bool) -> FontFamily {
    FontFamily::Name(
        if bold {
            "snapkit-bold"
        } else {
            "snapkit-regular"
        }
        .into(),
    )
}

pub(super) fn id(size: f32, bold: bool) -> FontId {
    FontId::new(size, family(bold))
}

// 不能把数据库为粗体请求返回的最近常规字形当作真粗体；TTC 的索引也不能省略。
pub(crate) fn select(db: &Database, cjk: bool, bold: bool) -> Option<FontData> {
    let names = if cjk { CJK } else { LATIN };
    let rank = |face: &FaceInfo| {
        let weight = face.weight.0;
        if face.style != Style::Normal
            || !(if bold { 600..=900 } else { 300..=550 }).contains(&weight)
        {
            return None;
        }
        let priority = names
            .iter()
            .position(|name| {
                face.families
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                (cjk && face
                    .families
                    .iter()
                    .any(|(_, lang)| *lang == Language::Chinese_PeoplesRepublicOfChina))
                .then_some(names.len())
            })?;
        Some((
            priority,
            weight.abs_diff(if bold { 700 } else { 400 }),
            face.id,
        ))
    };
    let mut faces: Vec<_> = db.faces().filter_map(rank).collect();
    faces.sort_by_key(|&(priority, distance, _)| (priority, distance));
    let sample = if cjk { "中文截图" } else { "AaB1" };
    faces.into_iter().find_map(|(_, _, id)| {
        db.with_face_data(id, |bytes, index| {
            // 用与 egui 相同的解析器校验；损坏、缺字或只有位图的字体继续回退。
            let face = FontRef::try_from_slice_and_index(bytes, index).ok()?;
            for ch in sample.chars() {
                let glyph = face.glyph_id(ch);
                if glyph.0 == 0 {
                    return None;
                }
                face.outline(glyph)?;
            }
            let mut data = FontData::from_owned(bytes.to_vec());
            data.index = index;
            Some(data)
        })?
    })
}

fn definitions(db: &Database) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut regular = Vec::new();
    let mut bold = Vec::new();
    for (cjk, prefix) in [(false, "latin"), (true, "cjk")] {
        for (is_bold, chain) in [(false, &mut regular), (true, &mut bold)] {
            if let Some(data) = select(db, cjk, is_bold) {
                let name = format!(
                    "snapkit-{prefix}-{}",
                    if is_bold { "bold" } else { "regular" }
                );
                fonts.font_data.insert(name.clone(), data.into());
                chain.push(name);
            }
        }
    }
    // 字重缺失时沿用常规字形，两条链都保留 egui 默认西文和符号。
    let defaults = fonts.families.entry(FontFamily::Proportional).or_default();
    regular.extend(defaults.iter().cloned());
    bold.extend(regular.iter().cloned());
    // 工具提示使用 Proportional，复用标注的系统中文字体。
    if let Some(name) = ["snapkit-cjk-regular", "snapkit-cjk-bold"]
        .into_iter()
        .find(|name| fonts.font_data.contains_key(*name))
    {
        defaults.push(name.into());
    }
    fonts.families.insert(family(false), regular);
    fonts.families.insert(family(true), bold);
    fonts
}

pub(crate) fn context() -> Context {
    let ctx = Context::default();
    ctx.set_fonts(definitions(&Database::new()));
    ctx
}

pub(super) fn chinese(ctx: &Context, ui: crate::UiOptions) -> bool {
    ui.tooltips
        && ui.locale == crate::Locale::ZhCn
        && ctx.fonts_mut(|f| f.has_glyphs(&FontId::proportional(13.), "拖动框选单击吸附窗口取消"))
}

fn font_key() -> egui::Id {
    egui::Id::new("snapkit-system-fonts")
}

fn load_system() -> FontDefinitions {
    let mut db = Database::new();
    db.load_system_fonts();
    definitions(&db)
}

#[cfg(target_os = "macos")]
pub(crate) fn hint_fonts() -> FontDefinitions {
    // 保留所有自定义字体族，即使系统字体枚举失败也可使用常规字形。
    std::panic::catch_unwind(load_system).unwrap_or_else(|_| definitions(&Database::new()))
}

pub(crate) fn install(ctx: &Context, fonts: FontDefinitions) {
    ctx.set_fonts(fonts);
    ctx.data_mut(|d| d.insert_temp(font_key(), true));
}

pub(crate) fn loaded(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(font_key()).is_some())
}

// 中文提示在第一帧就需要字体；关闭提示或使用英文时仍延迟到文字标注。
pub(crate) fn prepare(ctx: &Context, selection: &Selection) {
    let needs_hints = selection.ui.tooltips && selection.ui.locale == crate::Locale::ZhCn;
    if !needs_hints
        && selection.tool != Tool::Text
        && !selection.marks.iter().any(|m| m.tool == Tool::Text)
    {
        return;
    }
    if loaded(ctx) {
        return;
    }
    install(ctx, load_system());
}

#[cfg(test)]
mod tests {
    use super::*;
    const WEIGHTS: &[u8] = include_bytes!("../../tests/fixtures/weights-test.ttc");

    #[test]
    fn no_system_fonts_use_english_hints_and_keep_both_families_valid() {
        let ctx = context();
        let _ = ctx.run(Default::default(), |ctx| {
            assert!(!chinese(
                ctx,
                crate::UiOptions {
                    tooltips: true,
                    locale: crate::Locale::ZhCn
                }
            ));
            ctx.fonts_mut(|fonts| {
                for bold in [false, true] {
                    assert!(fonts.has_glyphs(&id(18., bold), "Drag to select  ABC 123"));
                }
                let families = &fonts.definitions().families;
                assert_eq!(families[&family(true)], families[&family(false)]);
            });
        });
    }

    #[test]
    fn ttc_keeps_real_weight_and_shares_system_glyphs_with_ui() {
        // 同一份 Noto Sans SC 的 400 / 700 小子集，只供测试，不编入产品。
        let mut db = Database::new();
        db.load_font_data(WEIGHTS.to_vec());
        let fonts = definitions(&db);
        let regular = &fonts.font_data["snapkit-cjk-regular"];
        let bold = &fonts.font_data["snapkit-cjk-bold"];
        assert_eq!((regular.index, bold.index), (0, 1));
        assert_eq!(fonts.families[&family(true)][0], "snapkit-cjk-bold");
        let ctx = Context::default();
        ctx.set_fonts(fonts);
        let _ = ctx.run(Default::default(), |ctx| {
            ctx.fonts_mut(|f| {
                assert!(f.has_glyphs(&id(24., true), "中文截图"));
                assert!(f.has_glyphs(&FontId::proportional(13.), "中文截图"));
            });
            // 测试字库只有少量汉字，不能完整显示提示时也退回英文。
            assert!(!chinese(
                ctx,
                crate::UiOptions {
                    tooltips: true,
                    locale: crate::Locale::ZhCn
                }
            ));
        });
    }

    #[test]
    fn invalid_and_missing_bold_faces_fall_back_to_regular() {
        let mut db = Database::new();
        db.load_font_data(WEIGHTS.to_vec());
        let bold = db
            .faces()
            .find(|face| face.weight == fontdb::Weight::BOLD)
            .unwrap()
            .id;
        db.remove_face(bold);
        let regular = db.faces().next().unwrap().clone();
        let mut damaged = regular.clone();
        damaged.weight = fontdb::Weight::BOLD;
        damaged.source = fontdb::Source::Binary(std::sync::Arc::new(vec![0u8; 12]));
        db.push_face_info(damaged);
        let mut bad_index = regular.clone();
        bad_index.index = 99;
        db.push_face_info(bad_index);
        let fonts = definitions(&db);
        assert_eq!(
            fonts.families[&family(true)],
            fonts.families[&family(false)]
        );
        assert_eq!(fonts.families[&family(true)][0], "snapkit-cjk-regular");
        assert_eq!(fonts.font_data["snapkit-cjk-regular"].index, 0);
    }

    #[test]
    fn chinese_hints_load_before_text_and_respect_locale() {
        let ctx = context();
        let mut s = Selection::default();
        let key = egui::Id::new("snapkit-system-fonts");
        s.ui.tooltips = true;
        s.ui.locale = crate::Locale::EnUs;
        prepare(&ctx, &s);
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(key)), None);
        s.ui.locale = crate::Locale::ZhCn;
        prepare(&ctx, &s);
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(key)), Some(true));
        let _ = ctx.run(Default::default(), |ctx| {
            let available = ctx.fonts_mut(|f| {
                f.has_glyphs(&FontId::proportional(13.), "拖动框选单击吸附窗口取消")
            });
            assert_eq!(chinese(ctx, s.ui), available);
            assert!(!chinese(
                ctx,
                crate::UiOptions {
                    tooltips: true,
                    locale: crate::Locale::EnUs
                }
            ));
        });
    }

    #[test]
    fn text_preparation_is_lazy_and_reuses_loaded_faces() {
        let ctx = context();
        let mut s = Selection::default();
        let key = egui::Id::new("snapkit-system-fonts");
        prepare(&ctx, &s);
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(key)), None);
        s.tool = Tool::Text;
        prepare(&ctx, &s);
        let _ = ctx.run(Default::default(), |ctx| {
            ctx.fonts_mut(|fonts| {
                for bold in [false, true] {
                    assert!(fonts.has_glyphs(&id(18., bold), "SnapKit 123"));
                    if fonts
                        .definitions()
                        .font_data
                        .contains_key("snapkit-cjk-regular")
                    {
                        assert!(fonts.has_glyphs(&id(18., bold), "中文截图"));
                    }
                }
            });
        });
        let before = ctx.fonts(|f| f.definitions().font_data.clone());
        prepare(&ctx, &s);
        let _ = ctx.run(Default::default(), |_| {});
        ctx.fonts(|f| {
            let defs = f.definitions();
            for (name, data) in &before {
                assert!(std::sync::Arc::ptr_eq(data, &defs.font_data[name]));
            }
            if defs.font_data.contains_key("snapkit-cjk-bold") {
                assert!(defs.families[&family(true)].contains(&"snapkit-cjk-bold".to_owned()));
                assert!(!defs.families[&family(false)].contains(&"snapkit-cjk-bold".to_owned()));
            }
        });
    }
}
