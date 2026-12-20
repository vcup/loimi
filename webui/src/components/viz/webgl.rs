//! Minimal WebGL2 helpers: context probe, shader compilation and the raster
//! program. Everything degrades to Canvas 2D when WebGL2 is unavailable.
use crate::components::viz::ChartTheme;
use wasm_bindgen::JsCast;

pub enum GlSupport {
    WebGl2(web_sys::WebGl2RenderingContext),
    Unavailable,
}

/// Try to acquire a WebGL2 context. A failure (no GPU, blocked, llvmpipe
/// refusal) is a normal outcome and returns `Unavailable`.
pub fn gl_context(canvas: &web_sys::HtmlCanvasElement) -> GlSupport {
    let attributes = web_sys::WebGlContextAttributes::new();
    attributes.set_alpha(true);
    attributes.set_antialias(false);
    attributes.set_preserve_drawing_buffer(false);
    let context = canvas
        .get_context_with_context_options("webgl2", &attributes)
        .ok()
        .flatten()
        .and_then(|value| value.dyn_into::<web_sys::WebGl2RenderingContext>().ok());
    match context {
        Some(context) if !context.is_context_lost() => GlSupport::WebGl2(context),
        _ => GlSupport::Unavailable,
    }
}

/// Whether the browser can create a WebGL2 context at all (used by the
/// observability views to label the renderer once).
pub fn webgl2_available() -> bool {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return false;
    };
    let Ok(canvas) = document
        .create_element("canvas")
        .map(|element| element.dyn_into::<web_sys::HtmlCanvasElement>())
    else {
        return false;
    };
    let Ok(canvas) = canvas else { return false };
    matches!(gl_context(&canvas), GlSupport::WebGl2(_))
}

fn compile(
    context: &web_sys::WebGl2RenderingContext,
    kind: u32,
    source: &str,
) -> Option<web_sys::WebGlShader> {
    let shader = context.create_shader(kind)?;
    context.shader_source(&shader, source);
    context.compile_shader(&shader);
    if context
        .get_shader_parameter(&shader, web_sys::WebGl2RenderingContext::COMPILE_STATUS)
        .as_bool()
        .unwrap_or(false)
    {
        Some(shader)
    } else {
        None
    }
}

/// Compile and link the metric raster program (position + rgb attributes).
pub fn raster_program(context: &web_sys::WebGl2RenderingContext) -> Option<web_sys::WebGlProgram> {
    const VERTEX: &str = "#version 300 es\nlayout(location=0) in vec2 a_pos; layout(location=1) in vec3 a_color; out vec3 v_color; void main() { v_color = a_color; gl_Position = vec4(a_pos, 0.0, 1.0); }";
    const FRAGMENT: &str = "#version 300 es\nprecision mediump float; in vec3 v_color; out vec4 out_color; void main() { out_color = vec4(v_color, 1.0); }";
    let vertex = compile(
        context,
        web_sys::WebGl2RenderingContext::VERTEX_SHADER,
        VERTEX,
    )?;
    let fragment = compile(
        context,
        web_sys::WebGl2RenderingContext::FRAGMENT_SHADER,
        FRAGMENT,
    )?;
    let program = context.create_program()?;
    context.attach_shader(&program, &vertex);
    context.attach_shader(&program, &fragment);
    context.link_program(&program);
    if context
        .get_program_parameter(&program, web_sys::WebGl2RenderingContext::LINK_STATUS)
        .as_bool()
        .unwrap_or(false)
    {
        Some(program)
    } else {
        None
    }
}

/// A pool-matrix component: rows × columns cells with a label, rendered with
/// WebGL2 when available and Canvas 2D otherwise.
#[derive(Clone, Debug, PartialEq)]
pub struct PoolCell {
    pub row: String,
    pub col: String,
    pub value: Option<f64>,
}

/// Placeholder type kept so views can name the WebGL-backed matrix without
/// depending on its internals; the implementation lives in `raster.rs`.
pub type PoolMatrixRows = Vec<(String, Vec<Option<f64>>)>;

/// Resolve the palette for a WebGL draw; the caller passes it so theme changes
/// repaint with the same colours the CSS uses.
pub fn palette_for_webgl() -> ChartTheme {
    ChartTheme::read()
}
