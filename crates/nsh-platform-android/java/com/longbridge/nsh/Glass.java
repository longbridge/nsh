package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.RecordingCanvas;
import android.graphics.Rect;
import android.graphics.RenderEffect;
import android.graphics.RenderNode;
import android.graphics.RuntimeShader;
import android.view.View;

/**
 * `glassEffect` (API 33+, `RuntimeShader`): the glass material drawn from a
 * view's {@link Backdrop}. The backdrop node holds what is behind the view,
 * recorded small and blurred by the material's blur ({@link #blurRadius});
 * this draws it at the view's full size into {@link #node}, whose render
 * effect runs {@link #SOURCE} over it at full resolution: the edge refracts,
 * the body takes the material's tint, and a rim and an inner highlight
 * outline the shape. The view's background draws {@link #node} where it
 * would draw the plain backdrop, clipped to its shape (`Decor.draw`).
 *
 * {@link #node} only refers to the backdrop node, so it is recorded again
 * only when its size changes: a new recording of the backdrop shows through
 * the reference, as the plain backdrop's does through the view's display list.
 */
@TargetApi(33)
final class Glass implements View.OnAttachStateChangeListener {
    /**
     * The material's blur deviation (pt): regular is the measured frost;
     * clear is barely frosted. The rest of each style lives in the shader.
     */
    private static final float REGULAR_SIGMA = 10, CLEAR_SIGMA = 3;

    /**
     * The material over the blurred backdrop, in points. `backdrop` is the
     * node's content: the blurred backdrop at the view's size (px).
     */
    static final String SOURCE = ""
            + "uniform shader backdrop;\n"
            + "uniform float2 size;\n" // The view (px).
            + "uniform float density;\n" // Px per point.
            + "uniform float4 radii;\n" // Fitted corner radii (pt): top left, top right, bottom right, bottom left.
            + "uniform float clearStyle;\n" // 0 regular, 1 clear.
            + "uniform float4 tint;\n" // `glassTintColor`, unpremultiplied (alpha 0: none).
            + "\n"
            // Refraction: the band inside the edge (pt) that bends, how far it bends (pt) and how
            // much it gathers what is behind it towards the center.
            + "const float EDGE = 12.0;\n"
            + "const float REFRACT = 6.0;\n"
            + "const float MAG = 0.15;\n"
            // Regular: what is behind mixed towards a near white, then resaturated.
            + "const float REGULAR_WHITE = 0.977;\n"
            + "const float REGULAR_TINT = 0.525;\n"
            + "const float REGULAR_SATURATION = 2.2;\n"
            // Clear: what is behind brightened, not whitened, and not resaturated. Regular and
            // clear both match the reference material on light and dark backgrounds.
            + "const float CLEAR_GAIN = 1.3;\n"
            + "const float CLEAR_LIFT = 0.103;\n"
            // Inner highlight strength.
            + "const float INNER = 0.02;\n"
            // How deep (pt) the edge terms reach: the refraction band (`EDGE`), the thickness shade,
            // the rim and the inner highlight all vanish past it, so deeper pixels are the body only.
            // Keep it at least `EDGE` and past the rim and highlight (under 2 pt).
            + "const float FLAT = 22.0;\n"
            + "const float3 LUMA = float3(0.2126, 0.7152, 0.0722);\n"
            + "\n"
            // The rounded box's signed distance (pt), each quadrant with its corner's radius (a
            // radius of half the height or more makes a capsule). The outline is the view's box:
            // the glass draws only inside it (the node is the view's size and the background clips
            // to its shape), so an outline grown past the box would cut the rim off.
            + "float sdf(float2 pt) {\n"
            + "  float2 extent = size / density * 0.5;\n"
            + "  float2 p = pt - extent;\n"
            + "  float r = p.x > 0.0 ? (p.y > 0.0 ? radii.z : radii.y) : (p.y > 0.0 ? radii.w : radii.x);\n"
            + "  r = min(r, min(extent.x, extent.y));\n"
            + "  float2 q = abs(p) - extent + float2(r);\n"
            + "  return length(max(q, float2(0.0))) + min(max(q.x, q.y), 0.0) - r;\n"
            + "}\n"
            + "\n"
            // The outward normal: the distance's gradient.
            + "float2 normalAt(float2 pt) {\n"
            + "  float e = 0.5;\n"
            + "  float2 n = float2(sdf(pt + float2(e, 0.0)) - sdf(pt - float2(e, 0.0)),\n"
            + "                    sdf(pt + float2(0.0, e)) - sdf(pt - float2(0.0, e)));\n"
            + "  float l = length(n);\n"
            + "  return l < 1e-4 ? float2(0.0) : n / l;\n"
            + "}\n"
            + "\n"
            // The blurred backdrop at a point (pt), unpremultiplied.
            + "float3 behind(float2 pt) {\n"
            + "  half4 c = backdrop.eval(pt * density);\n"
            + "  return c.a > 0.0 ? float3(c.rgb) / float(c.a) : float3(0.0);\n"
            + "}\n"
            + "\n"
            // The body: regular mixes towards a near white and resaturates what is left; clear
            // brightens what is behind. `glassTintColor`: the tint, shaded by the body's lightness,
            // over the body by its alpha.
            + "float3 body(float3 col) {\n"
            + "  float3 regular = mix(col, float3(REGULAR_WHITE), REGULAR_TINT);\n"
            + "  float rl = dot(regular, LUMA);\n"
            + "  regular = clamp(float3(rl) + (regular - float3(rl)) * REGULAR_SATURATION, 0.0, 1.0);\n"
            + "  float3 clear = clamp(col * CLEAR_GAIN + CLEAR_LIFT, 0.0, 1.0);\n"
            + "  col = mix(regular, clear, clearStyle);\n"
            + "  float3 tinted = tint.rgb * (0.4 + 0.6 * dot(col, LUMA));\n"
            + "  return mix(col, tinted, tint.a);\n"
            + "}\n"
            + "\n"
            + "half4 main(float2 fragCoord) {\n"
            + "  float2 pt = fragCoord / density;\n"
            + "  float d = sdf(pt);\n"
            + "  float aa = 1.0 / density;\n"
            + "  float inside = 1.0 - smoothstep(-aa, aa, d);\n"
            + "  if (inside <= 0.0) return half4(0.0);\n"
            + "  float depth = -d;\n"
            // Most of a large surface: one sample, no normal (four fewer `sdf` calls).
            + "  if (depth >= FLAT) return half4(half3(clamp(body(behind(pt)), 0.0, 1.0)), 1.0);\n"
            + "  float2 n = normalAt(pt);\n"
            + "  float2 center = size / density * 0.5;\n"
            // The edge band gathers what is behind towards the center and bends it inwards, more
            // towards the outline; the middle is unmagnified.
            + "  float band = 1.0 - clamp(depth / EDGE, 0.0, 1.0);\n"
            + "  float bend = band * band * REFRACT;\n"
            + "  float pull = band * band * band;\n"
            + "  float2 base = center + (pt - center) * (1.0 - MAG * pull) - n * bend;\n"
            + "  float3 col = body(behind(base));\n"
            // Thickness: a faint shade inside the top edge and the ends.
            + "  float dip = smoothstep(2.0, 4.0, depth) * (1.0 - smoothstep(5.0, FLAT, depth))\n"
            + "      * max(max(-n.y, 0.0), 0.5 * abs(n.x));\n"
            + "  col *= 1.0 - 0.025 * dip;\n"
            // The rim: the backdrop at the pixel, slightly desaturated and darkened, darker and
            // a little wider at the ends.
            + "  float side = pow(abs(n.x), 3.0);\n"
            + "  float lineAt = 0.35 + 0.35 * side;\n"
            + "  float rim = 1.0 - smoothstep(lineAt - 0.25, lineAt + 0.1, depth);\n"
            + "  float3 raw = behind(pt);\n"
            + "  float rawLuma = dot(raw, LUMA);\n"
            + "  float3 rimRaw = mix(float3(rawLuma), raw, 0.8);\n"
            + "  float rimSlope = mix(0.90, 0.70, side);\n"
            + "  float rimOffset = mix(0.03, 0.075, side);\n"
            + "  float3 rimCol = max(rimRaw * rimSlope - float3(rimOffset), float3(0.0));\n"
            + "  col = mix(col, rimCol, rim);\n"
            // The inner highlight just inside the rim, along the top and bottom, lifting darker
            // glass more and taking some of the backdrop's hue.
            + "  float inner = smoothstep(lineAt, lineAt + 0.25, depth) * (1.0 - smoothstep(lineAt + 0.35, lineAt + 1.15, depth));\n"
            + "  float3 hue = clamp(raw / max(rawLuma, 0.02), 0.0, 2.0);\n"
            + "  col += inner * pow(abs(n.y), 3.0) * INNER * (float3(1.0) + 12.0 * (float3(1.0) - col))\n"
            + "      * mix(float3(1.0), hue, 0.5);\n"
            + "  col = clamp(col, 0.0, 1.0);\n"
            + "  return half4(half3(col * inside), half(inside));\n"
            + "}\n";

    private final View view;
    /** The backdrop drawn through the material, at the view's size. */
    final RenderNode node = new RenderNode("nsh-glass");
    private final RuntimeShader shader = new RuntimeShader(SOURCE);
    /** What {@link #node} was recorded at and the uniforms were set to (NaN: not yet). */
    private int width = -1, height = -1;
    private final float[] radii = {Float.NaN, Float.NaN, Float.NaN, Float.NaN};
    private float density = Float.NaN;
    private int style = -1;
    private int tint;
    private boolean effectStale = true;

    Glass(View view) {
        this.view = view;
        view.addOnAttachStateChangeListener(this);
    }

    /**
     * The blur radius {@link Backdrop#setBlur} takes for the material
     * `style` (1 regular, 2 clear): hwui converts a radius to the deviation
     * as 0.57735 r + 0.5 (`Blur::convertRadiusToSigma`).
     */
    static float blurRadius(int style, float density) {
        float sigmaPx = (style == 2 ? CLEAR_SIGMA : REGULAR_SIGMA) * density;
        return Math.max(0, (sigmaPx - 0.5f) / 0.57735f);
    }

    /** The material (1 regular, 2 clear) and its tint (alpha 0: none). */
    void set(int style, int tint, float density) {
        if (style == this.style && tint == this.tint && density == this.density) return;
        this.style = style;
        this.tint = tint;
        if (density != this.density) {
            this.density = density;
            shader.setFloatUniform("density", density);
            // The corners are in points.
            radii[0] = Float.NaN;
        }
        shader.setFloatUniform("clearStyle", style == 2 ? 1 : 0);
        shader.setFloatUniform("tint", Color.red(tint) / 255f, Color.green(tint) / 255f, Color.blue(tint) / 255f,
                Color.alpha(tint) / 255f);
        effectStale = true;
        view.invalidate();
    }

    /**
     * Draws `backdrop` (the blurred backdrop node) through the material over
     * `b`, with corner radii `fitted` (px; the caller clips to the shape).
     */
    void draw(Canvas canvas, RenderNode backdrop, Rect b, float[] fitted) {
        if (!canvas.isHardwareAccelerated() || !backdrop.hasDisplayList()) return;
        int w = b.width(), h = b.height();
        if (w <= 0 || h <= 0) return;
        if (w != width || h != height || !node.hasDisplayList()) {
            width = w;
            height = h;
            node.setPosition(0, 0, w, h);
            RecordingCanvas c = node.beginRecording(w, h);
            try {
                c.drawRenderNode(backdrop);
            } finally {
                node.endRecording();
            }
            shader.setFloatUniform("size", w, h);
            effectStale = true;
        }
        if (fitted[0] != radii[0] || fitted[1] != radii[1] || fitted[2] != radii[2] || fitted[3] != radii[3]) {
            System.arraycopy(fitted, 0, radii, 0, 4);
            shader.setFloatUniform("radii", fitted[0] / density, fitted[1] / density, fitted[2] / density,
                    fitted[3] / density);
            effectStale = true;
        }
        // An effect copies the shader's uniforms when it is made: one is made again after they change.
        if (effectStale) {
            node.setRenderEffect(RenderEffect.createRuntimeShaderEffect(shader, "backdrop"));
            effectStale = false;
        }
        canvas.save();
        canvas.translate(b.left, b.top);
        canvas.drawRenderNode(node);
        canvas.restore();
    }

    /** Stops drawing (the view no longer has glass). */
    void release() {
        view.removeOnAttachStateChangeListener(this);
        node.setRenderEffect(null);
        node.discardDisplayList();
    }

    @Override
    public void onViewAttachedToWindow(View v) {
        // The next draw records the node again.
    }

    @Override
    public void onViewDetachedFromWindow(View v) {
        node.discardDisplayList();
    }
}
