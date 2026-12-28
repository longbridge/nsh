package com.longbridge.nsh;

/** `glassTintColor`, worked out for the shader of {@link Glass} when its material is set, not per frame. */
final class GlassTint {
    private GlassTint() {}

    /**
     * What `tint` lays over the glass: `{dark, light, through}`, 3 + 3 + 1
     * values, for the layer dark + light * l + through * c over a body of
     * color c and lightness l. Over regular glass the tint is shaded by l in
     * the light appearance and keeps its color in the dark one. Over clear
     * glass, as iOS does: a color is itself over white, and darker and a
     * little more saturated (in HSL) the darker the glass; an exact
     * gray (white and black too) keeps its lightness, more contrasted, and
     * lets some of the glass through.
     */
    static float[] layer(int tint, boolean clear, boolean night) {
        float[] c = {(tint >> 16 & 255) / 255f, (tint >> 8 & 255) / 255f, (tint & 255) / 255f};
        float max = Math.max(c[0], Math.max(c[1], c[2])), min = Math.min(c[0], Math.min(c[1], c[2]));
        float l = (max + min) / 2;
        boolean gray = max == min;
        float[] out = new float[7];
        for (int i = 0; i < 3; i++) {
            float dark;
            if (!clear) dark = night ? c[i] : 0.4f * c[i];
            else if (gray) dark = 1.189f * c[i] - 0.253f;
            else dark = Math.min(0.53f * l + 0.686f * (c[i] - l) * l / Math.min(l, 1 - l), 1);
            out[i] = dark;
            out[i + 3] = clear && gray ? 0 : c[i] - dark;
        }
        out[6] = clear && gray ? 0.307f : 0;
        return out;
    }
}
