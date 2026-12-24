//! WeChat packaging writer unit tests.

use std::fs;

use vmz_compiler::miniprogram::wechat_pack::{
    emit_wechat_page, lower_miniprogram_wechat_packaging, rasterize_svg_png, wechat_page_stem,
};
use vmz_protocol::VmzModuleKind;
use vmz_types::{
    Binding, BindingId, DeploymentView, Effect, EffectId, ExprId, FieldId, FieldKind, IrDepPath,
    PROGRAM_SCHEMA, ProgramModule, ProgramUnit, ProgramUnitKind, ReactiveComponent, RouteTabDecl,
    StateSlot, StubStatus, UnitId, ViewAttr, ViewAttrValue, ViewEach, ViewNode, ViewStatus,
    ViewView, WritePath,
};

fn home_unit() -> ProgramUnit {
    let view = ViewView {
        status: ViewStatus::Native,
        binding_ids: vec![BindingId(0), BindingId(2), BindingId(3), BindingId(4)],
        region_ids: vec![],
        roots: vec![ViewNode::Element {
            tag: "div".into(),
            attrs: vec![ViewAttr {
                name: "class".into(),
                value: ViewAttrValue::Static { value: "page".into() },
                binding: None,
                modifiers: Vec::new(),
            }],
            children: vec![
                ViewNode::Element {
                    tag: "div".into(),
                    attrs: vec![
                        ViewAttr {
                            name: "class".into(),
                            value: ViewAttrValue::Static { value: "loc".into() },
                            binding: None,
                            modifiers: Vec::new(),
                        },
                        ViewAttr {
                            name: "@click".into(),
                            value: ViewAttrValue::Interp { expr: "onStore".into() },
                            binding: Some(BindingId(2)),
                            modifiers: Vec::new(),
                        },
                    ],
                    children: vec![ViewNode::Interp {
                        expr: "store".into(),
                        binding: Some(BindingId(0)),
                    }],
                    each: None,
                    verbatim: false,
                },
                ViewNode::Element {
                    tag: "div".into(),
                    attrs: vec![ViewAttr {
                        name: "class".into(),
                        value: ViewAttrValue::Static { value: "deal".into() },
                        binding: None,
                        modifiers: Vec::new(),
                    }],
                    children: vec![ViewNode::Interp {
                        expr: "item.title".into(),
                        binding: Some(BindingId(1)),
                    }],
                    each: Some(ViewEach {
                        list_expr: "deals".into(),
                        as_name: "item".into(),
                        key_expr: Some("item.id".into()),
                        list_binding: Some(BindingId(3)),
                        key_binding: None,
                        region: None,
                    }),
                    verbatim: false,
                },
                ViewNode::If {
                    region: None,
                    binding: Some(BindingId(4)),
                    branches: vec![vmz_types::ViewIfBranch {
                        cond: Some("showBanner".into()),
                        body: Box::new(ViewNode::Text { value: "banner".into() }),
                    }],
                },
            ],
            each: None,
            verbatim: false,
        }],
    };
    let reactive = ReactiveComponent {
        name: "HomePage".into(),
        state_slots: vec![
            StateSlot { id: FieldId(0), name: "store".into(), kind: FieldKind::State },
            StateSlot { id: FieldId(1), name: "deals".into(), kind: FieldKind::State },
            StateSlot { id: FieldId(2), name: "showBanner".into(), kind: FieldKind::State },
        ],
        properties: vec![],
        bindings: vec![
            Binding::Text {
                id: BindingId(0),
                reads: vec![IrDepPath::Field(FieldId(0))],
                region: None,
                expr: Some(ExprId(1)),
            },
            Binding::Event {
                id: BindingId(2),
                reads: vec![],
                region: None,
                expr: Some(ExprId(0)),
                attr: "@click".into(),
            },
            Binding::EachList {
                id: BindingId(3),
                reads: vec![IrDepPath::Field(FieldId(1))],
                region: None,
                expr: Some(ExprId(2)),
            },
            Binding::IfCond {
                id: BindingId(4),
                reads: vec![IrDepPath::Field(FieldId(2))],
                region: None,
                expr: Some(ExprId(3)),
            },
        ],
        effects: vec![Effect {
            id: EffectId(0),
            name: "onStore".into(),
            reads: vec![],
            writes: vec![WritePath { path: IrDepPath::Field(FieldId(0)) }],
            async_boundary: false,
            calls: vec![],
            opaque_callee: false,
            star_reasons: vec![],
        }],
        control_regions: vec![],
        exprs: vec![],
    };
    ProgramUnit {
        id: UnitId { unit_id: 0 },
        name: "HomePage".into(),
        kind: ProgramUnitKind::Component,
        semantic: Default::default(),
        reactive,
        view,
        plan: Default::default(),
        resource: Default::default(),
        motion: Default::default(),
        lifetime: Default::default(),
        server: Default::default(),
        deployment: DeploymentView {
            status: StubStatus::Partial,
            unit_kind: Some(VmzModuleKind::Page),
            chunk_id: Some("pages/home".into()),
            client_entry: None,
            program_ir: None,
            region_ids: vec![],
            capabilities: vec![],
            server_module_id: None,
            client_calls: vec![],
            resume_entries: vec![],
            tab: None,
        },
        graph: Default::default(),
    }
}

#[test]
fn stem_follows_wechat_page_file_layout() {
    assert_eq!(wechat_page_stem("pages/home"), "pages/home/home");
    assert_eq!(wechat_page_stem("pages/index"), "pages/index/index");
}

#[test]
fn emit_matches_rewrite_mini_home_markers() {
    let (wxml, wxss, patches) =
        emit_wechat_page(&home_unit(), ".page { padding: 24rpx; }\n").expect("ok");
    assert!(wxml.contains("<view class=\"page\">"), "{wxml}");
    assert!(wxml.contains("bindtap=\"onStore\""), "{wxml}");
    assert!(wxml.contains("wx:for=\"{{b.B_3}}\""), "{wxml}");
    assert!(wxml.contains("wx:if=\"{{b.B_4}}\""), "{wxml}");
    assert!(wxml.contains("{{item.title}}"), "{wxml}");
    assert!(!wxml.contains("@click"), "{wxml}");
    assert!(wxss.contains("24rpx"), "{wxss}");
    assert!(patches.contains_key(&0), "{patches:?}");
    assert!(patches.contains_key(&3), "{patches:?}");
    assert!(patches.contains_key(&4), "{patches:?}");
    assert!(!patches.contains_key(&2), "event binding must not seed data: {patches:?}");
}

#[test]
fn writes_pages_under_dist_wechat() {
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("vmz-wechat-pack-{nanos}"));
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::create_dir_all(dir.join("src/pages")).unwrap();
    fs::write(
        dir.join("src/pages/home.vmz"),
        r#"<template><div>{store}</div></template>
<script client>
export default class HomePage {
  store = 'Waitrose';
  deals = [{ id: 'd1', title: 'deal' }];
  showBanner = true;
}
</script>
"#,
    )
    .unwrap();
    let module = ProgramModule {
        schema: PROGRAM_SCHEMA.into(),
        source: "src/pages/home.vmz".into(),
        units: vec![home_unit()],
    };
    let body =
        data_text_json::data::to_json_pretty_string(&data_model::ToData::to_data(&module)).unwrap();
    fs::write(dir.join("dist").join("home.program.json"), body).unwrap();
    fs::write(dir.join("dist").join("vmz.css"), ".page { color: #3d6b2f; }\n").unwrap();
    fs::create_dir_all(dir.join("dist/_vmz")).unwrap();
    fs::write(
        dir.join("dist/_vmz/wechat-packaging.json"),
        r#"{ "schema": "vmz.target.wechat_packaging.v0", "appId": "wx47094018073f0644", "projectName": "waitrose-vmz-shell", "title": "Waitrose" }
"#,
    )
    .unwrap();

    let report = lower_miniprogram_wechat_packaging(&dir);
    assert!(report.status == vmz_protocol::CheckReportStatus::Ready, "{:?}", report.diagnostics);
    assert_eq!(report.pack_root, "dist/wechat");
    let wxml_path = dir.join("dist/wechat/pages/home/home.wxml");
    let wxss_path = dir.join("dist/wechat/pages/home/home.wxss");
    let page_js = dir.join("dist/wechat/pages/home/home.js");
    let app_json = dir.join("dist/wechat/app.json");
    let app_js = dir.join("dist/wechat/app.js");
    let project = dir.join("dist/wechat/project.config.json");
    let wxml = fs::read_to_string(&wxml_path).unwrap();
    let wxss = fs::read_to_string(&wxss_path).unwrap();
    assert!(wxml.contains("bindtap=\"onStore\""), "{wxml}");
    assert!(wxml.contains("wx:if=\"{{b.B_4}}\""), "{wxml}");
    assert!(wxss.contains("#3d6b2f") || wxss.contains(".page"), "{wxss}");
    let page_js_body = fs::read_to_string(&page_js).unwrap();
    assert!(page_js_body.contains("onShareAppMessage"), "{page_js_body}");
    assert!(page_js_body.contains("Waitrose"), "{page_js_body}");
    assert!(page_js_body.contains("b:"), "{page_js_body}");
    assert!(page_js_body.contains("B_0:"), "{page_js_body}");
    assert!(page_js_body.contains("B_3:"), "{page_js_body}");
    assert!(page_js_body.contains("B_4:"), "{page_js_body}");
    assert!(
        !page_js_body.contains("store:"),
        "must seed BindingId paths, not field names: {page_js_body}"
    );
    assert!(
        fs::read_to_string(&app_js).unwrap().contains("App("),
        "{}",
        fs::read_to_string(&app_js).unwrap()
    );
    let project_json: data_model::DataValue =
        data_text_json::data::parse_data(&fs::read_to_string(project).unwrap()).unwrap();
    assert_eq!(project_json["compileType"].as_str(), Some("miniprogram"), "{project_json}");
    assert_eq!(project_json["miniprogramRoot"].as_str(), Some("./"), "{project_json}");
    assert_eq!(project_json["appid"].as_str(), Some("wx47094018073f0644"), "{project_json}");
    assert_eq!(project_json["projectname"].as_str(), Some("waitrose-vmz-shell"), "{project_json}");
    let app: data_model::DataValue =
        data_text_json::data::parse_data(&fs::read_to_string(app_json).unwrap()).unwrap();
    assert_eq!(app["window"]["navigationBarTitleText"].as_str(), Some("Waitrose"), "{app}");
    assert_eq!(app["window"]["navigationBarBackgroundColor"].as_str(), Some("#3D6B2F"), "{app}");
    assert_eq!(app["window"]["navigationBarTextStyle"].as_str(), Some("white"), "{app}");
    assert!(
        app["pages"].as_array().unwrap().iter().any(|p| p.as_str() == Some("pages/home/home")),
        "{app}"
    );
    assert!(app.get("tabBar").is_none(), "{app}");
    let _ = fs::remove_dir_all(&dir);
}

const TAB_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24" fill="currentColor"/></svg>"#;

#[test]
fn rasterize_svg_writes_png_magic() {
    let png = rasterize_svg_png(TAB_SVG, 81).expect("png");
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']), "len={}", png.len());
    assert!(png.len() > 32);
}

#[test]
fn custom_tab_bar_from_route_tab_and_svg() {
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("vmz-wechat-tab-{nanos}"));
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::create_dir_all(dir.join("assets")).unwrap();
    fs::write(dir.join("assets/tab-home.svg"), TAB_SVG).unwrap();
    fs::write(dir.join("assets/tab-me.svg"), TAB_SVG).unwrap();

    let mut home = home_unit();
    home.deployment.tab = Some(RouteTabDecl {
        order: 0,
        label: "首页".into(),
        icon: "assets/tab-home.svg".into(),
        selected_icon: None,
    });
    let mut me = home_unit();
    me.name = "MePage".into();
    me.deployment.chunk_id = Some("pages/me".into());
    me.deployment.tab = Some(RouteTabDecl {
        order: 4,
        label: "我的".into(),
        icon: "assets/tab-me.svg".into(),
        selected_icon: None,
    });
    let module = ProgramModule {
        schema: PROGRAM_SCHEMA.into(),
        source: "src/pages/home.vmz".into(),
        units: vec![home, me],
    };
    fs::write(
        dir.join("dist").join("pages.program.json"),
        data_text_json::data::to_json_pretty_string(&data_model::ToData::to_data(&module)).unwrap(),
    )
    .unwrap();

    let report = lower_miniprogram_wechat_packaging(&dir);
    assert!(report.status == vmz_protocol::CheckReportStatus::Ready, "{:?}", report.diagnostics);
    let app: data_model::DataValue = data_text_json::data::parse_data(
        &fs::read_to_string(dir.join("dist/wechat/app.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(app["tabBar"]["custom"].as_bool(), Some(true), "{app}");
    let list = app["tabBar"]["list"].as_array().expect("list");
    assert_eq!(list.len(), 2, "{app}");
    assert_eq!(list[0]["pagePath"].as_str(), Some("pages/home/home"));
    assert_eq!(list[0]["text"].as_str(), Some("首页"));
    assert_eq!(list[0]["iconPath"].as_str(), Some("assets/tab-home.png"));
    assert_eq!(list[0]["selectedIconPath"].as_str(), Some("assets/tab-home-on.png"));
    assert_eq!(list[1]["pagePath"].as_str(), Some("pages/me/me"));
    let pages = app["pages"].as_array().unwrap();
    assert_eq!(pages[0].as_str(), Some("pages/home/home"), "{app}");
    assert_eq!(pages[1].as_str(), Some("pages/me/me"), "{app}");
    let home_png = fs::read(dir.join("dist/wechat/assets/tab-home.png")).unwrap();
    let home_on = fs::read(dir.join("dist/wechat/assets/tab-home-on.png")).unwrap();
    assert!(home_png.starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(home_on.starts_with(&[0x89, b'P', b'N', b'G']));
    let tab_js = fs::read_to_string(dir.join("dist/wechat/custom-tab-bar/index.js")).unwrap();
    assert!(tab_js.contains("switchTab"), "{tab_js}");
    assert!(tab_js.contains("pages/home/home"), "{tab_js}");
    let home_js = fs::read_to_string(dir.join("dist/wechat/pages/home/home.js")).unwrap();
    assert!(home_js.contains("getTabBar"), "{home_js}");
    assert!(home_js.contains("selected: 0"), "{home_js}");
    let app_wxss = fs::read_to_string(dir.join("dist/wechat/app.wxss")).unwrap();
    assert!(app_wxss.contains("tab-spacer"), "{app_wxss}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn page_wxss_stays_on_owning_sfc() {
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("vmz-wechat-wxss-{nanos}"));
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(
        dir.join("dist/vmz-style.css"),
        "/* vmz style layer: Scss */\n/* src/pages/home.vmz */\n.home-only { color: #3d6b2f; }\n/* src/pages/cart.vmz */\n.cart-only { padding-bottom: 160rpx; }\n",
    )
    .unwrap();
    let home = ProgramModule {
        schema: PROGRAM_SCHEMA.into(),
        source: "src/pages/home.vmz".into(),
        units: vec![home_unit()],
    };
    let mut cart_unit = home_unit();
    cart_unit.name = "CartPage".into();
    cart_unit.deployment.chunk_id = Some("pages/cart".into());
    let cart = ProgramModule {
        schema: PROGRAM_SCHEMA.into(),
        source: "src/pages/cart.vmz".into(),
        units: vec![cart_unit],
    };
    fs::write(
        dir.join("dist/home.program.json"),
        data_text_json::data::to_json_pretty_string(&data_model::ToData::to_data(&home)).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.join("dist/cart.program.json"),
        data_text_json::data::to_json_pretty_string(&data_model::ToData::to_data(&cart)).unwrap(),
    )
    .unwrap();

    let report = lower_miniprogram_wechat_packaging(&dir);
    assert!(report.status == vmz_protocol::CheckReportStatus::Ready, "{:?}", report.diagnostics);
    let home_wxss = fs::read_to_string(dir.join("dist/wechat/pages/home/home.wxss")).unwrap();
    let cart_wxss = fs::read_to_string(dir.join("dist/wechat/pages/cart/cart.wxss")).unwrap();
    assert!(home_wxss.contains("home-only"), "{home_wxss}");
    assert!(!home_wxss.contains("cart-only"), "{home_wxss}");
    assert!(cart_wxss.contains("cart-only"), "{cart_wxss}");
    assert!(!cart_wxss.contains("home-only"), "{cart_wxss}");
    let app_wxss = fs::read_to_string(dir.join("dist/wechat/app.wxss")).unwrap();
    assert!(!app_wxss.contains("home-only"), "{app_wxss}");
    assert!(!app_wxss.contains("cart-only"), "{app_wxss}");
    let _ = fs::remove_dir_all(&dir);
}
