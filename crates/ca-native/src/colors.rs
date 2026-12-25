//! The workbench's colours by VS Code's colour ids: the theme's value, else the next id VS Code falls back to, else
//! VS Code's own default for a dark or a light theme (its colour registry's), so a theme that names few colours
//! looks as it does in VS Code.

use floem::peniko::Color;

/// A colour written as VS Code writes them: #rgb, #rgba, #rrggbb or #rrggbbaa.
pub fn hex(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    let n = |i: usize, w: usize| u8::from_str_radix(&h[i..i + w], 16).ok();
    let one = |i: usize| n(i, 1).map(|v| v * 17);
    match h.len() {
        3 => Some(Color::rgb8(one(0)?, one(1)?, one(2)?)),
        4 => Some(Color::rgba8(one(0)?, one(1)?, one(2)?, one(3)?)),
        6 => Some(Color::rgb8(n(0, 2)?, n(2, 2)?, n(4, 2)?)),
        8 => Some(Color::rgba8(n(0, 2)?, n(2, 2)?, n(4, 2)?, n(6, 2)?)),
        _ => None,
    }
}

macro_rules! colors {
    ($($field:ident: [$($id:literal),+], $dark:literal, $light:literal;)+) => {
        /// Every colour the workbench draws with.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Colors {
            pub dark: bool,
            /// The focus ring's width (`widgets/look.rs`), wider with strong rings on (`accessibility::adjusted`).
            pub ring: f64,
            $(pub $field: Color,)+
        }

        impl Colors {
            pub fn of(theme: &ca_themes::Theme) -> Colors {
                let dark = theme.is_dark();
                let colors = &theme.json["colors"];
                let pick = |ids: &[&str], d: &str, l: &str| {
                    ids.iter()
                        .find_map(|id| colors[*id].as_str().and_then(hex))
                        .or_else(|| hex(if dark { d } else { l }))
                        .unwrap_or(Color::rgb8(0x80, 0x80, 0x80))
                };
                let mut c =
                    Colors { dark, ring: crate::widgets::look::RING, $($field: pick(&[$($id),+], $dark, $light),)+ };
                high_contrast(theme, &mut c);
                c
            }

            /// Every colour by its field, for what is written for the page (`page_lists.rs`).
            #[cfg(test)]
            pub fn each(&self) -> Vec<(&'static str, Color)> {
                vec![$((stringify!($field), self.$field),)+]
            }
        }

        /// The table below as it stands: each field, its ids, its dark and its light default.
        #[cfg(test)]
        pub const TABLE: &[(&str, &[&str], &str, &str)] =
            &[$((stringify!($field), &[$($id),+], $dark, $light),)+];
    };
}

/// VS Code's own defaults for a high contrast theme where they are not a dark or a light theme's: a pane's tabs
/// in the text's colour, the shown one's line in `contrastBorder` (the panel's `panelTitle.*` ids).
fn high_contrast(theme: &ca_themes::Theme, c: &mut Colors) {
    let colors = &theme.json["colors"];
    if !theme.json["type"].as_str().is_some_and(|t| t.starts_with("hc")) {
        return;
    }
    let named = |id: &str| colors[id].as_str().and_then(hex);
    if named("panelTitle.activeForeground").is_none() {
        c.panel_title = c.fg;
    }
    if named("panelTitle.inactiveForeground").is_none() {
        c.panel_title_inactive = c.panel_title;
    }
    if named("panelTitle.activeBorder").is_none()
        && let Some(border) = named("contrastBorder")
    {
        c.panel_title_border = border;
    }
}

colors! {
    fg: ["foreground"], "#CCCCCC", "#616161";
    desc: ["descriptionForeground"], "#CCCCCCB3", "#717171";
    icon: ["icon.foreground"], "#C5C5C5", "#424242";
    focus: ["focusBorder"], "#007FD4", "#0090F1";
    error: ["errorForeground"], "#F48771", "#A1260D";
    warning: ["editorWarning.foreground"], "#CCA700", "#BF8803";
    link: ["textLink.foreground"], "#3794FF", "#006AB1";
    shadow: ["widget.shadow"], "#0000005C", "#00000029";
    widget: ["editorWidget.background"], "#252526", "#F3F3F3";
    widget_border: ["editorWidget.border", "widget.border"], "#454545", "#C8C8C8";
    code: ["textCodeBlock.background"], "#0A0A0A66", "#DCDCDC66";
    preformat: ["textPreformat.foreground"], "#D7BA7D", "#A31515";
    preformat_bg: ["textPreformat.background"], "#FFFFFF1A", "#0000001A";
    quote_border: ["textBlockQuote.border"], "#007ACC80", "#007ACC80";
    ok: ["testing.iconPassed", "terminal.ansiGreen"], "#73C991", "#388A34";
    progress: ["progressBar.background"], "#0E70C0", "#0E70C0";

    title_bg: ["titleBar.activeBackground"], "#3C3C3C", "#DDDDDD";
    title_fg: ["titleBar.activeForeground"], "#CCCCCC", "#333333";
    title_inactive_bg: ["titleBar.inactiveBackground", "titleBar.activeBackground"], "#3C3C3C", "#DDDDDD";
    title_inactive_fg: ["titleBar.inactiveForeground"], "#CCCCCC99", "#33333399";
    title_border: ["titleBar.border", "contrastBorder"], "#00000000", "#00000000";
    command_bg: ["commandCenter.background"], "#FFFFFF0D", "#0000000D";
    command_fg: ["commandCenter.foreground", "titleBar.activeForeground"], "#CCCCCC", "#333333";
    command_border: ["commandCenter.border"], "#CCCCCC33", "#33333333";
    command_hover: ["commandCenter.activeBackground"], "#FFFFFF14", "#00000014";
    toolbar_hover: ["toolbar.hoverBackground"], "#5A5D5E50", "#B8B8B850";

    activity_bg: ["activityBar.background"], "#333333", "#2C2C2C";
    activity_fg: ["activityBar.foreground"], "#FFFFFF", "#FFFFFF";
    activity_inactive: ["activityBar.inactiveForeground"], "#FFFFFF66", "#FFFFFF66";
    activity_active_border: ["activityBar.activeBorder", "activityBar.foreground"], "#FFFFFF", "#FFFFFF";
    activity_border: ["activityBar.border", "contrastBorder"], "#00000000", "#00000000";
    badge_bg: ["activityBarBadge.background"], "#007ACC", "#007ACC";
    badge_fg: ["activityBarBadge.foreground"], "#FFFFFF", "#FFFFFF";
    warning_badge_bg: ["activityWarningBadge.background"], "#B27C00", "#B27C00";
    activity_drop: ["activityBar.dropBorder", "activityBar.foreground"], "#FFFFFF", "#FFFFFF";
    activity_top_fg: ["activityBarTop.foreground"], "#E7E7E7", "#424242";
    activity_top_inactive: ["activityBarTop.inactiveForeground"], "#E7E7E799", "#424242BF";
    activity_top_border: ["activityBarTop.activeBorder"], "#E7E7E7", "#424242";

    side_bg: ["sideBar.background"], "#252526", "#F3F3F3";
    side_fg: ["sideBar.foreground", "foreground"], "#CCCCCC", "#616161";
    side_border: ["sideBar.border", "contrastBorder"], "#00000000", "#00000000";
    side_title: ["sideBarTitle.foreground", "sideBar.foreground", "foreground"], "#BBBBBB", "#6F6F6F";
    section_bg: ["sideBarSectionHeader.background"], "#00000000", "#00000000";
    section_fg: ["sideBarSectionHeader.foreground", "sideBar.foreground", "foreground"], "#CCCCCC", "#616161";
    section_border: ["sideBarSectionHeader.border", "contrastBorder"], "#CCCCCC33", "#61616133";

    list_hover: ["list.hoverBackground"], "#2A2D2E", "#E8E8E8";
    list_selected: ["list.activeSelectionBackground"], "#04395E", "#0060C0";
    list_selected_fg: ["list.activeSelectionForeground", "foreground"], "#FFFFFF", "#FFFFFF";
    list_inactive: ["list.inactiveSelectionBackground"], "#37373D", "#E4E6F1";
    list_outline: ["list.focusAndSelectionOutline", "list.focusOutline", "focusBorder"], "#007FD4", "#0090F1";

    editor_bg: ["editor.background"], "#1E1E1E", "#FFFFFF";
    editor_fg: ["editor.foreground"], "#D4D4D4", "#000000";
    line_number: ["editorLineNumber.foreground"], "#858585", "#237893";
    line_number_active: ["editorLineNumber.activeForeground"], "#C6C6C6", "#0B216F";
    line_highlight: ["editor.lineHighlightBorder", "editor.lineHighlightBackground"], "#282828", "#EEEEEE";
    selection: ["editor.selectionBackground"], "#264F78", "#ADD6FF";
    cursor: ["editorCursor.foreground"], "#AEAFAD", "#000000";
    indent_guide: ["editorIndentGuide.background1", "editorIndentGuide.background"], "#404040", "#D3D3D3";
    whitespace: ["editorWhitespace.foreground"], "#E3E4E229", "#33333333";
    editor_ruler: ["editorRuler.foreground"], "#5A5A5A", "#D3D3D3";
    gutter_bg: ["editorGutter.background", "editor.background"], "#1E1E1E", "#FFFFFF";
    problem_error: ["editorError.foreground"], "#F14C4C", "#E51400";
    problem_info: ["editorInfo.foreground"], "#3794FF", "#1A85FF";
    problem_hint: ["editorHint.foreground"], "#EEEEEEB3", "#6C6C6C";
    light_bulb: ["editorLightBulb.foreground"], "#FFCC00", "#DDB100";
    code_lens: ["editorCodeLens.foreground"], "#999999", "#919191";
    ghost_text: ["editorGhostText.foreground"], "#FFFFFF56", "#00000077";
    breakpoint: ["debugIcon.breakpointForeground"], "#E51400", "#E51400";
    breakpoint_disabled: ["debugIcon.breakpointDisabledForeground"], "#848484", "#848484";
    breakpoint_unverified: ["debugIcon.breakpointUnverifiedForeground"], "#848484", "#848484";
    breakpoint_stackframe: ["debugIcon.breakpointCurrentStackframeForeground"], "#FFCC00", "#BE8700";
    breakpoint_focused_frame: ["debugIcon.breakpointStackframeForeground"], "#89D185", "#89D185";
    stack_frame_bg: ["editor.stackFrameHighlightBackground"], "#FFFF0033", "#FFFF6673";
    focused_frame_bg: ["editor.focusedStackFrameHighlightBackground"], "#7ABD7A4D", "#CEE7CE73";
    inline_values_fg: ["editor.inlineValuesForeground"], "#FFFFFF80", "#00000080";
    inline_values_bg: ["editor.inlineValuesBackground"], "#FFC80033", "#FFC80033";
    inlay_fg: ["editorInlayHint.foreground"], "#969696", "#969696";
    fold_bg: ["editor.foldBackground"], "#264F784D", "#ADD6FF4D";
    folding_control: ["editorGutter.foldingControlForeground", "icon.foreground"], "#C5C5C5", "#424242";
    inlay_bg: ["editorInlayHint.background"], "#4D4D4D1A", "#C4C4C41A";
    link_active: ["editorLink.activeForeground"], "#4E94CE", "#0000FF";
    hover_bg: ["editorHoverWidget.background", "editorWidget.background"], "#252526", "#F3F3F3";
    hover_fg: ["editorHoverWidget.foreground", "editorWidget.foreground", "foreground"], "#CCCCCC", "#616161";
    hover_border: ["editorHoverWidget.border", "editorWidget.border"], "#454545", "#C8C8C8";
    ruler_border: ["editorOverviewRuler.border"], "#7F7F7F4D", "#7F7F7F4D";
    ruler_error: ["editorOverviewRuler.errorForeground"], "#FF1212B3", "#FF1212B3";
    ruler_warning: ["editorOverviewRuler.warningForeground", "editorWarning.foreground"], "#CCA700", "#BF8803";
    ruler_info: ["editorOverviewRuler.infoForeground", "editorInfo.foreground"], "#3794FF", "#1A85FF";
    merge_current_header: ["merge.currentHeaderBackground"], "#40C8AE80", "#40C8AE80";
    merge_current_content: ["merge.currentContentBackground"], "#40C8AE33", "#40C8AE33";
    merge_incoming_header: ["merge.incomingHeaderBackground"], "#40A6FF80", "#40A6FF80";
    merge_incoming_content: ["merge.incomingContentBackground"], "#40A6FF33", "#40A6FF33";
    merge_common_header: ["merge.commonHeaderBackground"], "#60606066", "#60606066";
    merge_common_content: ["merge.commonContentBackground"], "#60606029", "#60606029";
    ruler_current: ["editorOverviewRuler.currentContentForeground"], "#40C8AE80", "#40C8AE80";
    ruler_incoming: ["editorOverviewRuler.incomingContentForeground"], "#40A6FF80", "#40A6FF80";
    ruler_common: ["editorOverviewRuler.commonContentForeground"], "#60606066", "#60606066";
    gutter_added: ["editorGutter.addedBackground"], "#487E02", "#48985D";
    gutter_modified: ["editorGutter.modifiedBackground"], "#1B81A8", "#2090D3";
    gutter_deleted: ["editorGutter.deletedBackground", "editorError.foreground"], "#F14C4C", "#E51400";
    ruler_added: ["editorOverviewRuler.addedForeground"], "#487E0299", "#48985D99";
    ruler_modified: ["editorOverviewRuler.modifiedForeground"], "#1B81A899", "#2090D399";
    ruler_deleted: ["editorOverviewRuler.deletedForeground"], "#F14C4C99", "#E5140099";
    minimap_bg: ["minimap.background", "editor.background"], "#1E1E1E", "#FFFFFF";
    minimap_slider: ["minimapSlider.background"], "#79797933", "#64646433";
    minimap_slider_hover: ["minimapSlider.hoverBackground"], "#64646459", "#64646459";
    minimap_slider_active: ["minimapSlider.activeBackground"], "#BFBFBF33", "#0000004C";
    minimap_selection: ["minimap.selectionHighlight", "editor.selectionBackground"], "#264F78", "#ADD6FF";
    sticky_bg: ["editorStickyScroll.background", "editor.background"], "#1E1E1E", "#FFFFFF";
    sticky_hover: ["editorStickyScrollHover.background"], "#2A2D2E", "#F0F0F0";
    sticky_shadow: ["editorStickyScroll.shadow", "scrollbar.shadow"], "#000000", "#DDDDDD";

    tabs_bg: ["editorGroupHeader.tabsBackground"], "#252526", "#F3F3F3";
    tabs_border: ["editorGroupHeader.tabsBorder"], "#00000000", "#00000000";
    tab_active_bg: ["tab.activeBackground", "editor.background"], "#1E1E1E", "#FFFFFF";
    tab_active_fg: ["tab.activeForeground"], "#FFFFFF", "#333333";
    tab_unfocused_active_fg: ["tab.unfocusedActiveForeground"], "#FFFFFF80", "#33333380";
    tab_inactive_bg: ["tab.inactiveBackground"], "#2D2D2D", "#ECECEC";
    tab_inactive_fg: ["tab.inactiveForeground"], "#FFFFFF80", "#33333380";
    tab_border: ["tab.border"], "#252526", "#F3F3F3";
    tab_top: ["tab.activeBorderTop"], "#00000000", "#00000000";
    tab_unfocused_top: ["tab.unfocusedActiveBorderTop"], "#00000000", "#00000000";
    tab_active_border: ["tab.activeBorder"], "#00000000", "#00000000";
    tab_unfocused_active_border: ["tab.unfocusedActiveBorder"], "#00000000", "#00000000";
    tab_hover: ["tab.hoverBackground", "tab.inactiveBackground"], "#2D2D2D", "#ECECEC";
    group_border: ["editorGroup.border"], "#444444", "#E7E7E7";
    breadcrumb: ["breadcrumb.foreground"], "#CCCCCCCC", "#616161CC";
    breadcrumb_bg: ["breadcrumb.background", "editor.background"], "#1E1E1E", "#FFFFFF";
    breadcrumb_focus: ["breadcrumb.focusForeground"], "#E0E0E0", "#4E4E4E";
    breadcrumb_picker: ["breadcrumbPicker.background", "editorWidget.background"], "#252526", "#F3F3F3";
    watermark: ["editorWatermark.foreground"], "#CCCCCC99", "#61616199";

    panel_bg: ["panel.background", "editor.background"], "#1E1E1E", "#FFFFFF";
    panel_border: ["panel.border"], "#80808059", "#80808059";
    panel_title: ["panelTitle.activeForeground"], "#E7E7E7", "#424242";
    panel_title_inactive: ["panelTitle.inactiveForeground"], "#E7E7E799", "#42424275";
    panel_title_border: ["panelTitle.activeBorder", "panelTitle.activeForeground"], "#E7E7E7", "#424242";

    status_bg: ["statusBar.background"], "#007ACC", "#007ACC";
    status_fg: ["statusBar.foreground"], "#FFFFFF", "#FFFFFF";
    status_border: ["statusBar.border", "contrastBorder"], "#00000000", "#00000000";
    status_hover: ["statusBarItem.hoverBackground"], "#FFFFFF1F", "#FFFFFF1F";
    status_prominent_bg: ["statusBarItem.prominentBackground"], "#00000080", "#00000080";
    status_prominent_hover: ["statusBarItem.prominentHoverBackground"], "#0000004D", "#0000004D";
    remote_bg: ["statusBarItem.remoteBackground"], "#16825D", "#16825D";
    remote_fg: ["statusBarItem.remoteForeground"], "#FFFFFF", "#FFFFFF";

    input_bg: ["input.background"], "#3C3C3C", "#FFFFFF";
    input_fg: ["input.foreground", "foreground"], "#CCCCCC", "#616161";
    input_border: ["input.border"], "#00000000", "#00000000";
    placeholder: ["input.placeholderForeground"], "#A6A6A6", "#767676";
    input_error: ["inputValidation.errorBorder"], "#BE1100", "#BE1100";
    input_error_bg: ["inputValidation.errorBackground"], "#5A1D1D", "#F2DEDE";

    button_bg: ["button.background"], "#0E639C", "#007ACC";
    button_fg: ["button.foreground"], "#FFFFFF", "#FFFFFF";
    button_hover: ["button.hoverBackground"], "#1177BB", "#0062A3";
    button2_bg: ["button.secondaryBackground"], "#3A3D41", "#5F6A79";
    button2_fg: ["button.secondaryForeground"], "#FFFFFF", "#FFFFFF";
    button2_hover: ["button.secondaryHoverBackground"], "#45494E", "#4C5561";
    button_border: ["button.border", "contrastBorder"], "#00000000", "#00000000";
    option_bg: ["inputOption.activeBackground"], "#007FD466", "#0090F133";
    option_border: ["inputOption.activeBorder"], "#007ACC", "#007ACC";
    option_fg: ["inputOption.activeForeground"], "#FFFFFF", "#000000";

    scrollbar: ["scrollbarSlider.background"], "#79797966", "#64646466";
    scrollbar_hover: ["scrollbarSlider.hoverBackground"], "#646464B3", "#646464B3";
    scrollbar_active: ["scrollbarSlider.activeBackground"], "#BFBFBF66", "#00000099";
    sash: ["sash.hoverBorder", "focusBorder"], "#007FD4", "#0090F1";
    drop_bg: ["sideBar.dropBackground", "panel.dropBackground", "editorGroup.dropBackground"], "#53595D80", "#2677CB2D";

    menu_bg: ["menu.background", "dropdown.background"], "#252526", "#FFFFFF";
    menu_fg: ["menu.foreground", "dropdown.foreground", "foreground"], "#CCCCCC", "#616161";
    menu_selected: ["menu.selectionBackground", "list.activeSelectionBackground"], "#04395E", "#0060C0";
    menu_selected_fg: ["menu.selectionForeground", "list.activeSelectionForeground"], "#FFFFFF", "#FFFFFF";
    menu_border: ["menu.border", "widget.border"], "#454545", "#CECECE";
    menu_separator: ["menu.separatorBackground"], "#606060", "#D4D4D4";

    quick_bg: ["quickInput.background", "editorWidget.background"], "#252526", "#F3F3F3";
    quick_fg: ["quickInput.foreground", "editorWidget.foreground", "foreground"], "#CCCCCC", "#616161";
    quick_border: ["widget.border", "contrastBorder", "editorWidget.border"], "#454545", "#C8C8C8";
    quick_focus_bg: ["quickInputList.focusBackground", "quickInput.list.focusBackground", "list.activeSelectionBackground"], "#04395E", "#0060C0";
    quick_focus_fg: ["quickInputList.focusForeground", "list.activeSelectionForeground"], "#FFFFFF", "#FFFFFF";
    highlight: ["list.highlightForeground"], "#2AAAFF", "#0066BF";
    highlight_focus: ["list.focusHighlightForeground", "list.highlightForeground"], "#2AAAFF", "#BBE7FF";
    key_bg: ["keybindingLabel.background"], "#8080802B", "#DDDDDD66";
    key_fg: ["keybindingLabel.foreground"], "#CCCCCC", "#555555";
    key_border: ["keybindingLabel.border"], "#33333399", "#CCCCCC66";
    key_bottom: ["keybindingLabel.bottomBorder"], "#44444499", "#BBBBBB66";
    key_table_header: ["keybindingTable.headerBackground"], "#CCCCCC0A", "#6161610A";
    key_table_rows: ["keybindingTable.rowsBackground"], "#CCCCCC0A", "#6161610A";
    symbol_class: ["symbolIcon.classForeground"], "#EE9D28", "#D67E00";
    symbol_enum: ["symbolIcon.enumeratorForeground"], "#EE9D28", "#D67E00";
    symbol_function: ["symbolIcon.functionForeground"], "#B180D7", "#652D90";
    symbol_method: ["symbolIcon.methodForeground"], "#B180D7", "#652D90";
    symbol_interface: ["symbolIcon.interfaceForeground"], "#75BEFF", "#007ACC";
    symbol_variable: ["symbolIcon.variableForeground"], "#75BEFF", "#007ACC";
    symbol_field: ["symbolIcon.fieldForeground"], "#75BEFF", "#007ACC";
    symbol_struct: ["symbolIcon.structForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_namespace: ["symbolIcon.namespaceForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_constant: ["symbolIcon.constantForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_string: ["symbolIcon.stringForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_constructor: ["symbolIcon.constructorForeground"], "#B180D7", "#652D90";
    symbol_event: ["symbolIcon.eventForeground"], "#EE9D28", "#D67E00";
    symbol_enum_member: ["symbolIcon.enumeratorMemberForeground"], "#75BEFF", "#007ACC";
    symbol_keyword: ["symbolIcon.keywordForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_snippet: ["symbolIcon.snippetForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_text: ["symbolIcon.textForeground", "foreground"], "#CCCCCC", "#616161";
    symbol_property: ["symbolIcon.propertyForeground", "foreground"], "#CCCCCC", "#616161";

    suggest_bg: ["editorSuggestWidget.background", "editorWidget.background"], "#252526", "#F3F3F3";
    suggest_border: ["editorSuggestWidget.border", "editorWidget.border"], "#454545", "#C8C8C8";
    suggest_fg: ["editorSuggestWidget.foreground", "editor.foreground"], "#D4D4D4", "#000000";
    suggest_selected_bg: ["editorSuggestWidget.selectedBackground", "quickInputList.focusBackground", "list.activeSelectionBackground"], "#04395E", "#0060C0";
    suggest_selected_fg: ["editorSuggestWidget.selectedForeground", "quickInputList.focusForeground", "list.activeSelectionForeground"], "#FFFFFF", "#FFFFFF";
    suggest_selected_icon: ["editorSuggestWidget.selectedIconForeground", "quickInputList.focusIconForeground", "list.activeSelectionIconForeground", "list.activeSelectionForeground"], "#FFFFFF", "#FFFFFF";
    suggest_highlight: ["editorSuggestWidget.highlightForeground", "list.highlightForeground"], "#2AAAFF", "#0066BF";
    suggest_focus_highlight: ["editorSuggestWidget.focusHighlightForeground", "list.focusHighlightForeground", "list.highlightForeground"], "#2AAAFF", "#BBE7FF";

    notice_bg: ["inputValidation.warningBackground"], "#352A05", "#F6F5D2";
    notice_border: ["inputValidation.warningBorder"], "#B89500", "#B89500";

    chat_request: ["chat.requestBubbleBackground", "chat.requestBackground", "list.hoverBackground"], "#2A2D2E", "#F2F2F2";
    chat_flash: ["editor.findMatchHighlightBackground"], "#EA5C0055", "#EA5C0055";
    diff_added: ["diffEditor.insertedLineBackground", "diffEditor.insertedTextBackground"], "#9BB95533", "#9CCC2C40";
    diff_removed: ["diffEditor.removedLineBackground", "diffEditor.removedTextBackground"], "#FF000033", "#FF000033";
    diff_added_text: ["diffEditor.insertedTextBackground"], "#9CCC2C33", "#9CCC2C40";
    diff_removed_text: ["diffEditor.removedTextBackground"], "#FF000033", "#FF000033";
    diff_fill: ["diffEditor.diagonalFill"], "#CCCCCC33", "#22222233";
    added_fg: ["gitDecoration.addedResourceForeground"], "#81B88B", "#587C0C";
    removed_fg: ["gitDecoration.deletedResourceForeground"], "#C74E39", "#AD0707";
    scm_modified: ["gitDecoration.modifiedResourceForeground"], "#E2C08D", "#895503";
    scm_untracked: ["gitDecoration.untrackedResourceForeground"], "#73C991", "#007100";
    scm_renamed: ["gitDecoration.renamedResourceForeground"], "#73C991", "#007100";
    scm_conflict: ["gitDecoration.conflictingResourceForeground"], "#E4676B", "#AD0707";
    scm_ignored: ["gitDecoration.ignoredResourceForeground"], "#8C8C8C", "#8E8E90";
    scm_stage_modified: ["gitDecoration.stageModifiedResourceForeground"], "#E2C08D", "#895503";
    scm_stage_deleted: ["gitDecoration.stageDeletedResourceForeground"], "#C74E39", "#AD0707";
    list_error_fg: ["list.errorForeground"], "#F88070", "#B01011";
    list_warning_fg: ["list.warningForeground"], "#CCA700", "#855F00";
    scm_count_bg: ["badge.background"], "#4D4D4D", "#C4C4C4";
    scm_count_fg: ["badge.foreground"], "#FFFFFF", "#333333";
    terminal_bg: ["terminal.background", "panel.background", "editor.background"], "#1E1E1E", "#FFFFFF";
    terminal_fg: ["terminal.foreground"], "#CCCCCC", "#333333";
    terminal_selection: ["terminal.selectionBackground", "editor.selectionBackground"], "#264F78", "#ADD6FF";

    picker_group_fg: ["pickerGroup.foreground"], "#3794FF", "#0066BF";
    picker_group_border: ["pickerGroup.border"], "#3F3F46", "#CCCEDB";
    quick_title_bg: ["quickInputTitle.background"], "#FFFFFF1B", "#0000000F";
    notify_bg: ["notifications.background", "editorWidget.background"], "#252526", "#F3F3F3";
    notify_fg: ["notifications.foreground", "editorWidget.foreground", "foreground"], "#CCCCCC", "#616161";
    notify_border: ["notifications.border", "notificationCenterHeader.background"], "#303031", "#E5E5E5";
    notify_header_bg: ["notificationCenterHeader.background"], "#303031", "#E7E7E7";
    notify_header_fg: ["notificationCenterHeader.foreground", "notifications.foreground", "foreground"], "#CCCCCC", "#616161";
    notify_outline: ["notificationCenter.border", "notificationToast.border", "widget.border", "contrastBorder"], "#00000000", "#00000000";
    notify_info: ["notificationsInfoIcon.foreground", "editorInfo.foreground"], "#3794FF", "#1A85FF";
    notify_warning: ["notificationsWarningIcon.foreground", "editorWarning.foreground"], "#CCA700", "#BF8803";
    notify_error: ["notificationsErrorIcon.foreground", "editorError.foreground"], "#F14C4C", "#E51400";
    checkbox_bg: ["checkbox.background", "dropdown.background"], "#3C3C3C", "#FFFFFF";
    checkbox_fg: ["checkbox.foreground", "dropdown.foreground"], "#F0F0F0", "#616161";
    checkbox_border: ["checkbox.border", "dropdown.border"], "#6B6B6B", "#919191";
    settings_header: ["settings.headerForeground"], "#E7E7E7", "#444444";
    settings_modified: ["settings.modifiedItemIndicator"], "#0C7D9D", "#66AFE0";
    settings_row_hover: ["settings.rowHoverBackground"], "#2A2D2E80", "#E8E8E880";
    settings_dropdown_bg: ["settings.dropdownBackground", "dropdown.background"], "#3C3C3C", "#FFFFFF";
    settings_dropdown_border: ["settings.dropdownBorder", "dropdown.border"], "#3C3C3C", "#CECECE";
    danger_bg: ["statusBarItem.errorBackground"], "#C72E0F", "#C72E0F";
    danger_fg: ["statusBarItem.errorForeground"], "#FFFFFF", "#FFFFFF";
    danger_hover: ["statusBarItem.errorHoverBackground"], "#DD3A1B", "#B02609";
    bracket1: ["editorBracketHighlight.foreground1"], "#FFD700", "#0431FA";
    bracket2: ["editorBracketHighlight.foreground2"], "#DA70D6", "#319331";
    bracket3: ["editorBracketHighlight.foreground3"], "#179FFF", "#7B3814";
    bracket4: ["editorBracketHighlight.foreground4"], "#00000000", "#00000000";
    bracket5: ["editorBracketHighlight.foreground5"], "#00000000", "#00000000";
    bracket6: ["editorBracketHighlight.foreground6"], "#00000000", "#00000000";
    bracket_unexpected: ["editorBracketHighlight.unexpectedBracket.foreground"], "#FF1212CC", "#FF1212CC";
    bracket_match_bg: ["editorBracketMatch.background"], "#0064001A", "#0064001A";
    bracket_match_border: ["editorBracketMatch.border"], "#888888", "#B9B9B9";
    word_highlight: ["editor.wordHighlightBackground"], "#575757B8", "#57575740";
    word_highlight_strong: ["editor.wordHighlightStrongBackground"], "#004972B8", "#0E639C40";
    word_highlight_text: ["editor.wordHighlightTextBackground", "editor.wordHighlightBackground"], "#575757B8", "#57575740";
    hover_highlight: ["editorHoverWidget.highlightForeground", "list.highlightForeground"], "#2AAAFF", "#0066BF";
    ruler_word_highlight: ["editorOverviewRuler.wordHighlightForeground"], "#A0A0A0CC", "#A0A0A0CC";
    ruler_word_highlight_strong: ["editorOverviewRuler.wordHighlightStrongForeground"], "#C0A0C0CC", "#C0A0C0CC";
    selection_highlight: ["editor.selectionHighlightBackground"], "#ADD6FF26", "#ADD6FF80";
    find_match: ["editor.findMatchBackground"], "#515C6A", "#A8AC94";
    find_match_highlight: ["editor.findMatchHighlightBackground"], "#EA5C0055", "#EA5C0055";
    peek_border: ["peekView.border"], "#3794FF", "#1A85FF";
    peek_title_bg: ["peekViewTitle.background"], "#252526", "#F3F3F3";
    peek_title_fg: ["peekViewTitleLabel.foreground"], "#FFFFFF", "#000000";
    peek_title_desc: ["peekViewTitleDescription.foreground"], "#CCCCCCB3", "#616161";
    peek_result_bg: ["peekViewResult.background"], "#252526", "#F3F3F3";
    peek_result_file: ["peekViewResult.fileForeground"], "#FFFFFF", "#1E1E1E";
    peek_result_line: ["peekViewResult.lineForeground"], "#BBBBBB", "#646465";
    peek_result_sel_bg: ["peekViewResult.selectionBackground"], "#3399FF33", "#3399FF33";
    peek_result_sel_fg: ["peekViewResult.selectionForeground"], "#FFFFFF", "#6C6C6C";
    peek_result_match: ["peekViewResult.matchHighlightBackground"], "#EA5C004D", "#EA5C004D";
    peek_editor_bg: ["peekViewEditor.background"], "#001F33", "#F2F8FC";
    peek_editor_gutter: ["peekViewEditorGutter.background", "peekViewEditor.background"], "#001F33", "#F2F8FC";
    peek_editor_match: ["peekViewEditor.matchHighlightBackground"], "#FF8F0099", "#F5D802DE";
    ruler_find: ["editorOverviewRuler.findMatchForeground"], "#D186167E", "#D186167E";
    unicode_border: ["editorUnicodeHighlight.border"], "#CCA700", "#BF8803";
    charts_fg: ["charts.foreground", "foreground"], "#CCCCCC", "#616161";
    charts_lines: ["charts.lines"], "#CCCCCC80", "#61616180";
    charts_blue: ["charts.blue"], "#3794FF", "#1A85FF";
    charts_purple: ["charts.purple"], "#B180D7", "#652D90";
    charts_orange: ["charts.orange"], "#D18616", "#D18616";
    charts_green: ["charts.green"], "#89D185", "#388A34";
    charts_yellow: ["charts.yellow"], "#CCA700", "#BF8803";
    charts_red: ["charts.red"], "#F14C4C", "#E51400";
    status_warning_bg: ["statusBarItem.warningBackground"], "#7A6400", "#725102";
    status_warning_fg: ["statusBarItem.warningForeground"], "#FFFFFF", "#FFFFFF";
    status_error_bg: ["statusBarItem.errorBackground"], "#C72E0F", "#611708";
    status_error_fg: ["statusBarItem.errorForeground"], "#FFFFFF", "#FFFFFF";
    banner_bg: ["banner.background", "list.activeSelectionBackground"], "#04395E", "#0060C0";
    banner_fg: ["banner.foreground", "list.activeSelectionForeground"], "#FFFFFF", "#FFFFFF";
    banner_icon: ["banner.iconForeground", "editorInfo.foreground"], "#3794FF", "#1A85FF";
    nb_cell_border: ["notebook.cellBorderColor", "list.inactiveSelectionBackground"], "#37373D", "#E4E6F1";
    nb_focused_cell: ["notebook.focusedCellBorder", "focusBorder"], "#007FD4", "#0090F1";
    nb_focused_editor: ["notebook.focusedEditorBorder", "focusBorder"], "#007FD4", "#0090F1";
    nb_editor_bg: ["notebook.cellEditorBackground", "sideBar.background"], "#252526", "#F3F3F3";
    nb_selected_bg: ["notebook.selectedCellBackground", "list.inactiveSelectionBackground"], "#37373D", "#E4E6F1";
    nb_toolbar_separator: ["notebook.cellToolbarSeparator"], "#80808059", "#80808059";
    nb_running: ["notebookStatusRunningIcon.foreground", "foreground"], "#CCCCCC", "#616161";
    nb_success: ["notebookStatusSuccessIcon.foreground"], "#89D185", "#388A34";
    nb_error: ["notebookStatusErrorIcon.foreground", "errorForeground"], "#F48771", "#A1260D";
    console_error: ["debugConsole.errorForeground", "errorForeground"], "#F48771", "#A1260D";
    console_warning: ["debugConsole.warningForeground", "editorWarning.foreground"], "#CCA700", "#BF8803";
    console_input_icon: ["debugConsoleInputIcon.foreground", "foreground"], "#CCCCCC", "#616161";
    debug_toolbar_bg: ["debugToolBar.background"], "#333333", "#F3F3F3";
    debug_start: ["debugIcon.startForeground"], "#89D185", "#388A34";
    debug_step: ["debugIcon.continueForeground"], "#75BEFF", "#007ACC";
    debug_stop: ["debugIcon.stopForeground"], "#F48771", "#A1260D";
    debug_restart: ["debugIcon.restartForeground"], "#89D185", "#388A34";
    debug_exception_bg: ["debugView.exceptionLabelBackground"], "#6C2022", "#A31515";
    debug_exception_fg: ["debugView.exceptionLabelForeground", "foreground"], "#CCCCCC", "#FFFFFF";
    debug_state_bg: ["debugView.stateLabelBackground"], "#88888844", "#88888844";
    debug_state_fg: ["debugView.stateLabelForeground", "foreground"], "#CCCCCC", "#616161";
    debug_name: ["debugTokenExpression.name"], "#C586C0", "#9B46B0";
    debug_value: ["debugTokenExpression.value"], "#CCCCCC99", "#6C6C6CB3";
    debug_string: ["debugTokenExpression.string"], "#CE9178", "#A31515";
    debug_number: ["debugTokenExpression.number"], "#B5CEA8", "#098658";
    debug_boolean: ["debugTokenExpression.boolean"], "#4E94CE", "#0000FF";
    debug_error: ["debugTokenExpression.error"], "#F48771", "#E51400";
    status_debugging_bg: ["statusBar.debuggingBackground"], "#CC6633", "#CC6633";
    status_debugging_fg: ["statusBar.debuggingForeground", "statusBar.foreground"], "#FFFFFF", "#FFFFFF";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_as_vs_code_writes_them() {
        assert_eq!(hex("#fff"), Some(Color::rgb8(255, 255, 255)));
        assert_eq!(hex("#0078D4"), Some(Color::rgb8(0, 0x78, 0xD4)));
        assert_eq!(hex("#FFFFFF12"), Some(Color::rgba8(255, 255, 255, 0x12)));
        assert_eq!(hex("red"), None);
    }

    #[test]
    fn dark_moderns_buttons_options_and_inactive_title_are_read() {
        let modern = Colors::of(&ca_themes::chosen(&ca_themes::built_in(), "dark-modern", true));
        let h = |s| hex(s).expect("a hex colour");
        assert_eq!(modern.button_border, h("#FFFFFF12"));
        assert_eq!((modern.option_bg, modern.option_border), (h("#2489DB82"), h("#2488DB")));
        assert_eq!((modern.title_inactive_bg, modern.title_inactive_fg), (h("#1F1F1F"), h("#9D9D9D")));
        assert_eq!(modern.tab_unfocused_top, h("#2B2B2B"));
        // A theme without them: no button border, and VS Code's option colours (focusBorder at 40 %).
        let bare = Colors::of(&ca_themes::Theme { id: "x".into(), json: serde_json::json!({"type": "dark"}) });
        assert_eq!(bare.button_border, Color::TRANSPARENT);
        assert_eq!((bare.option_bg, bare.option_border), (h("#007FD466"), h("#007ACC")));
    }

    #[test]
    fn a_theme_that_names_few_colours_gets_vs_codes_own() {
        let all = ca_themes::built_in();
        let modern = Colors::of(&ca_themes::chosen(&all, "dark-modern", true));
        assert_eq!(modern.activity_bg, Color::rgb8(0x18, 0x18, 0x18));
        assert_eq!(modern.tab_top, Color::rgb8(0, 0x78, 0xD4));
        let bare = ca_themes::Theme { id: "x".into(), json: serde_json::json!({"type": "dark", "colors": {}}) };
        assert_eq!(Colors::of(&bare).status_bg, Color::rgb8(0, 0x7A, 0xCC));
    }

    #[test]
    fn a_theme_that_names_only_the_editors_background_gives_it_to_the_terminal_too() {
        let json = serde_json::json!({"type": "dark", "colors": {"editor.background": "#1a1030"}});
        let c = Colors::of(&ca_themes::Theme { id: "x".into(), json });
        assert_eq!((c.panel_bg, c.terminal_bg), (Color::rgb8(0x1a, 0x10, 0x30), Color::rgb8(0x1a, 0x10, 0x30)));
    }

    #[test]
    fn a_high_contrast_themes_pane_tabs_are_in_its_text_colour_the_shown_one_lined_in_its_border() {
        let h = |s: &str| hex(s).expect("a hex colour");
        let json =
            serde_json::json!({"type": "hcLight", "colors": {"foreground": "#292929", "contrastBorder": "#0F4A85"}});
        let c = Colors::of(&ca_themes::Theme { id: "x".into(), json });
        assert_eq!(
            (c.panel_title, c.panel_title_inactive, c.panel_title_border),
            (h("#292929"), h("#292929"), h("#0F4A85"))
        );
        // A dark theme keeps VS Code's dimmer inactive tab, and a high contrast theme its own named colours.
        let json = serde_json::json!({"type": "dark", "colors": {"contrastBorder": "#0F4A85"}});
        assert_eq!(Colors::of(&ca_themes::Theme { id: "x".into(), json }).panel_title_inactive, h("#E7E7E799"));
        let json = serde_json::json!({"type": "hc", "colors": {"panelTitle.inactiveForeground": "#AAAAAA"}});
        assert_eq!(Colors::of(&ca_themes::Theme { id: "x".into(), json }).panel_title_inactive, h("#AAAAAA"));
    }
}
