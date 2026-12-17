use super::selection::Selection;
use crate::geometry::Point;
use crate::tools::ToolKind;

pub const TOOLBAR_HEIGHT: f32 = 40.0;
pub const TOOLBAR_PADDING: f32 = 8.0;
pub const BUTTON_SIZE: f32 = 32.0;
pub const BUTTON_COUNT: usize = 28;

/// What a toolbar button does when clicked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ButtonAction {
    /// Switch the active annotation tool.
    Tool(ToolKind),
    /// Select a preset color (index into `Color::presets()`).
    Color(usize),
    /// Switch the shape style: outline, dashed, filled.
    Style,
    Ocr,
    Upload,
    /// Run the command set in `[send] command` on the capture.
    Send,
    /// Start a scrolling capture of the selection.
    Scroll,
    Pin,
    Copy,
    Save,
}

/// Static definition of one toolbar button.
pub struct ButtonDef {
    pub action: ButtonAction,
    /// Screen Mark sprite name rendered by icons.rs; None for color swatches.
    pub icon: Option<&'static str>,
    pub tooltip: &'static str,
}

/// Single source of truth for the toolbar. Array order defines the button
/// indices that `ToolbarConfig::visible_button_indices()` refers to: the
/// tools first, in `tools::TOOL_ORDER`, then the colour swatches, then the
/// actions.
pub const BUTTONS: [ButtonDef; BUTTON_COUNT] = [
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Select),
        icon: Some("select"),
        tooltip: "Select",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Arrow),
        icon: Some("arrow"),
        tooltip: "Arrow",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Rectangle),
        icon: Some("rectangle"),
        tooltip: "Rectangle",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Circle),
        icon: Some("circle"),
        tooltip: "Circle",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::RoundedRect),
        icon: Some("rounded-rect"),
        tooltip: "Rounded Rect",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Line),
        icon: Some("line"),
        tooltip: "Line",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Pencil),
        icon: Some("pencil"),
        tooltip: "Pencil",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Highlight),
        icon: Some("highlight"),
        tooltip: "Highlight",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Spotlight),
        icon: Some("spotlight"),
        tooltip: "Spotlight",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Text),
        icon: Some("text"),
        tooltip: "Text",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Pixelate),
        icon: Some("pixelate"),
        tooltip: "Pixelate",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::StepMarker),
        icon: Some("step-marker"),
        tooltip: "Step Marker",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Eyedropper),
        icon: Some("eyedropper"),
        tooltip: "Eyedropper",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Measurement),
        icon: Some("measurement"),
        tooltip: "Measurement",
    },
    ButtonDef {
        action: ButtonAction::Tool(ToolKind::Redact),
        icon: Some("redact"),
        tooltip: "Redact: solid box",
    },
    ButtonDef {
        action: ButtonAction::Style,
        icon: Some("style-outline"),
        tooltip: "Shape style",
    },
    ButtonDef {
        action: ButtonAction::Color(0),
        icon: None,
        tooltip: "Red #ff5c6c (right-click: pick)",
    },
    ButtonDef {
        action: ButtonAction::Color(1),
        icon: None,
        tooltip: "Blue #74b8e8 (right-click: pick)",
    },
    ButtonDef {
        action: ButtonAction::Color(2),
        icon: None,
        tooltip: "Green #3ddc97 (right-click: pick)",
    },
    ButtonDef {
        action: ButtonAction::Color(3),
        icon: None,
        tooltip: "Yellow #ffc247 (right-click: pick)",
    },
    ButtonDef {
        action: ButtonAction::Color(4),
        icon: None,
        tooltip: "Mauve #b78cff (right-click: pick)",
    },
    ButtonDef {
        action: ButtonAction::Ocr,
        icon: Some("ocr"),
        tooltip: "OCR (Extract Text)",
    },
    ButtonDef {
        action: ButtonAction::Upload,
        icon: Some("upload"),
        tooltip: "Upload (Imgur)",
    },
    ButtonDef {
        action: ButtonAction::Send,
        icon: Some("send"),
        tooltip: "Send (runs your command)",
    },
    ButtonDef {
        action: ButtonAction::Scroll,
        icon: Some("scroll"),
        tooltip: "Scrolling capture",
    },
    ButtonDef {
        action: ButtonAction::Pin,
        icon: Some("pin"),
        tooltip: "Pin",
    },
    ButtonDef {
        action: ButtonAction::Copy,
        icon: Some("copy"),
        tooltip: "Copy",
    },
    ButtonDef {
        action: ButtonAction::Save,
        icon: Some("save"),
        tooltip: "Save",
    },
];

/// Toolbar that appears near the selection rectangle. Button layout/order is
/// defined by [`BUTTONS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Toolbar {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Resolve shortcuts once, when the overlay opens. A remapped or unbound key
/// must never advertise the default shortcut in the hover label.
pub fn tooltips(report: &crate::keys::Report) -> Vec<String> {
    use crate::keys::KeyId;

    BUTTONS
        .iter()
        .enumerate()
        .map(|(i, button)| {
            let key = match button.action {
                ButtonAction::Tool(_) => KeyId::Tool(i),
                ButtonAction::Color(_) => return button.tooltip.to_owned(),
                ButtonAction::Style => KeyId::Style,
                ButtonAction::Ocr => KeyId::Ocr,
                ButtonAction::Upload => KeyId::Upload,
                ButtonAction::Send => KeyId::Send,
                ButtonAction::Scroll => KeyId::Scroll,
                ButtonAction::Pin => KeyId::Pin,
                ButtonAction::Copy => KeyId::Copy,
                ButtonAction::Save => KeyId::Save,
            };
            match report.binding(key) {
                Some(binding) => format!("{} ({binding})", button.tooltip),
                None => button.tooltip.to_owned(),
            }
        })
        .collect()
}

impl Toolbar {
    /// Total width of the toolbar based on button count and padding.
    pub fn toolbar_width() -> f32 {
        TOOLBAR_PADDING + (BUTTON_COUNT as f32) * (BUTTON_SIZE + TOOLBAR_PADDING)
    }

    /// Total width for a dynamic number of visible buttons.
    pub fn toolbar_width_dynamic(visible_count: usize) -> f32 {
        TOOLBAR_PADDING + (visible_count as f32) * (BUTTON_SIZE + TOOLBAR_PADDING)
    }

    /// Position the toolbar centered below (or above) the selection.
    pub fn position_for(selection: &Selection, screen_height: f32) -> Self {
        Self::position_for_dynamic(selection, screen_height, BUTTON_COUNT)
    }

    /// Position the toolbar with a dynamic button count.
    pub fn position_for_dynamic(
        selection: &Selection,
        screen_height: f32,
        visible_count: usize,
    ) -> Self {
        let width = Self::toolbar_width_dynamic(visible_count);
        let height = TOOLBAR_HEIGHT;

        // The width-aware layout is used for live captures.
        let x = (selection.x + (selection.width - width) / 2.0).max(0.0);

        // Place below the selection by default
        let below_y = selection.y + selection.height + TOOLBAR_PADDING;

        // Flip above if toolbar would go off screen bottom, clamp to 0 minimum
        let y = if below_y + height > screen_height {
            (selection.y - height - TOOLBAR_PADDING).max(0.0)
        } else {
            below_y
        };

        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Keep the whole toolbar on the capture, including the last row of actions.
    pub fn position_in(
        selection: &Selection,
        screen_width: f32,
        screen_height: f32,
        count: usize,
    ) -> Self {
        let capacity = ((screen_width - TOOLBAR_PADDING) / (BUTTON_SIZE + TOOLBAR_PADDING))
            .floor()
            .max(1.) as usize;
        let rows = count.div_ceil(capacity).max(1);
        let columns = count.div_ceil(rows);
        let width = Self::toolbar_width_dynamic(columns);
        let height = rows as f32 * TOOLBAR_HEIGHT;
        let x = (selection.x + (selection.width - width) * 0.5)
            .round()
            .clamp(0., (screen_width - width).max(0.));
        let below = selection.y + selection.height + TOOLBAR_PADDING;
        let above = selection.y - TOOLBAR_PADDING - height;
        let y = if below + height <= screen_height
            || (above < 0. && screen_height - below > selection.y)
        {
            below.min(screen_height - height)
        } else {
            above
        };
        Self {
            x,
            y: y.max(0.).round(),
            width,
            height,
        }
    }

    /// Hit-test a point, returning the button index if hit.
    pub fn hit_test(&self, point: Point) -> Option<usize> {
        self.hit_test_dynamic(point, BUTTON_COUNT)
    }

    /// Hit-test with a dynamic visible button count, returning the visible index.
    pub fn hit_test_dynamic(&self, point: Point, visible_count: usize) -> Option<usize> {
        // Check if point is within toolbar bounds first
        if point.x < self.x
            || point.x > self.x + self.width
            || point.y < self.y
            || point.y > self.y + self.height
        {
            return None;
        }

        for i in 0..visible_count {
            let (bx, by, bw, bh) = self.button_rect(i);
            if point.x >= bx && point.x <= bx + bw && point.y >= by && point.y <= by + bh {
                return Some(i);
            }
        }
        None
    }

    /// Get the rectangle (x, y, width, height) for a button by index.
    pub fn button_rect(&self, index: usize) -> (f32, f32, f32, f32) {
        let pitch = BUTTON_SIZE + TOOLBAR_PADDING;
        let columns = ((self.width - TOOLBAR_PADDING) / pitch).round().max(1.) as usize;
        let bx = self.x + TOOLBAR_PADDING + (index % columns) as f32 * pitch;
        let by = self.y
            + (index / columns) as f32 * TOOLBAR_HEIGHT
            + (TOOLBAR_HEIGHT - BUTTON_SIZE) / 2.;
        (bx, by, BUTTON_SIZE, BUTTON_SIZE)
    }
}
