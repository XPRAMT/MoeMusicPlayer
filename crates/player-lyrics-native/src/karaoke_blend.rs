//! The karaoke line's soft edge (ADR 0041 D10): one sprite whose brush is, per pixel,
//! `accent image x m + text-colour image x (1 - m)`, `m` being the accent share at that pixel
//! (`rules::karaoke_accent_share`).
//!
//! A `CompositionEffectBrush` over three sources: the two cached line images (premultiplied) and a
//! `CompositionLinearGradientBrush` whose alpha is `m` (white, so it is `(m, m, m, m)` premultiplied). The graph is
//! three D2D arithmetic composites, none of which leaves `0..=1` in between:
//! `accent x m`, `text - text x m`, and their sum. It is a true cross-fade, so the result is as opaque as the two
//! images (which share their alpha: same layout, same shadow and outline), the shadow is drawn once, and an
//! antialiased glyph edge is not covered twice. Per frame only the gradient's offset is written.
//!
//! Stacking two sprites cannot give this: with complementary masks the band is `1 - m (1 - m) alpha` as opaque
//! (0.75 at its middle), and with only the accent one masked over the whole text-colour one every pixel that is
//! not fully opaque (glyph edges, the shadow) gets `m (1 - alpha)` of the lower image on top.

use windows::core::{implement, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectBrush, CompositionEffectFactory,
    CompositionEffectSourceParameter, CompositionGradientExtendMode,
    CompositionLinearGradientBrush, CompositionMappingMode, Compositor,
};
use windows_numerics::Vector2;

/// `CLSID_D2D1ArithmeticComposite`.
const ARITHMETIC_COMPOSITE: GUID = GUID::from_u128(0xfc151437_049a_4784_a24a_f1c4daf20987);

const ACCENT: &str = "accent";
const TEXT: &str = "text";
const SHARE: &str = "share";

/// The description of one D2D arithmetic composite, `c0 a b + c1 a + c2 b + c3` on premultiplied pixels
/// (what Win2D's `ArithmeticCompositeEffect` hands to `Compositor.CreateEffectFactory`).
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Arithmetic {
    coefficients: [f32; 4],
    sources: [IGraphicsEffectSource; 2],
}

impl IGraphicsEffectSource_Impl for Arithmetic_Impl {}

impl IGraphicsEffect_Impl for Arithmetic_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Arithmetic_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(ARITHMETIC_COMPOSITE)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        // Nothing of the graph is animated or set by name: the only moving value is the gradient brush's offset.
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(2)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            // D2D1_ARITHMETICCOMPOSITE_PROP_COEFFICIENTS
            0 => PropertyValue::CreateSingleArray(&self.coefficients)?.cast(),
            // D2D1_ARITHMETICCOMPOSITE_PROP_CLAMP_OUTPUT
            1 => PropertyValue::CreateBoolean(false)?.cast(),
            _ => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        self.sources
            .get(index as usize)
            .cloned()
            .ok_or_else(|| E_INVALIDARG.into())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(2)
    }
}

fn arithmetic(
    coefficients: [f32; 4],
    a: IGraphicsEffectSource,
    b: IGraphicsEffectSource,
) -> IGraphicsEffectSource {
    let effect: IGraphicsEffect = Arithmetic {
        coefficients,
        sources: [a, b],
    }
    .into();
    effect.cast().expect("an effect is an effect source")
}

fn parameter(name: &str) -> Result<IGraphicsEffectSource> {
    CompositionEffectSourceParameter::Create(&HSTRING::from(name))?.cast()
}

/// The compiled cross-fade; one per compositor, a brush per karaoke line.
pub(crate) struct KaraokeBlend {
    factory: CompositionEffectFactory,
}

impl KaraokeBlend {
    pub(crate) fn new(compositor: &Compositor) -> Result<Self> {
        let lit = arithmetic([1.0, 0.0, 0.0, 0.0], parameter(ACCENT)?, parameter(SHARE)?);
        let dim = arithmetic([-1.0, 1.0, 0.0, 0.0], parameter(TEXT)?, parameter(SHARE)?);
        let sum: IGraphicsEffect = arithmetic([0.0, 1.0, 1.0, 0.0], lit, dim).cast()?;
        Ok(Self {
            factory: compositor.CreateEffectFactory(&sum)?,
        })
    }

    /// `accent x m + text x (1 - m)`, `m` the alpha of `share` (all three in the sprite's own px).
    pub(crate) fn brush(
        &self,
        accent: &CompositionBrush,
        text: &CompositionBrush,
        share: &CompositionBrush,
    ) -> Result<CompositionEffectBrush> {
        let brush = self.factory.CreateBrush()?;
        brush.SetSourceParameter(&HSTRING::from(ACCENT), accent)?;
        brush.SetSourceParameter(&HSTRING::from(TEXT), text)?;
        brush.SetSourceParameter(&HSTRING::from(SHARE), share)?;
        Ok(brush)
    }
}

/// The accent share as a brush: alpha 1 up to `-half_width`, linear down to 0 at `half_width`, in px around the
/// brush's offset (`set_share_edge`), clamped beyond. `rules::karaoke_accent_share` with the edge at the offset.
pub(crate) fn share_brush(
    compositor: &Compositor,
    half_width: f64,
) -> Result<CompositionLinearGradientBrush> {
    // A hard edge (no band) still needs two distinct points: a band far below the 1/8 px the edge moves by.
    let half = half_width.max(1.0 / 64.0) as f32;
    let gradient = compositor.CreateLinearGradientBrush()?;
    gradient.SetMappingMode(CompositionMappingMode::Absolute)?;
    gradient.SetStartPoint(Vector2 { X: -half, Y: 0.0 })?;
    gradient.SetEndPoint(Vector2 { X: half, Y: 0.0 })?;
    gradient.SetExtendMode(CompositionGradientExtendMode::Clamp)?;
    let stops = gradient.ColorStops()?;
    for (offset, alpha) in [(0.0, 255), (1.0, 0)] {
        stops.Append(&compositor.CreateColorGradientStopWithOffsetAndColor(
            offset,
            Color {
                A: alpha,
                R: 255,
                G: 255,
                B: 255,
            },
        )?)?;
    }
    Ok(gradient)
}

/// Moves the share's edge to `x` px from the sprite's left: the one value a karaoke line writes per frame.
pub(crate) fn set_share_edge(share: &CompositionLinearGradientBrush, x: f64) -> Result<()> {
    share.SetOffset(Vector2 {
        X: x as f32,
        Y: 0.0,
    })
}
