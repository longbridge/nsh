package com.longbridge.nsh;

/** `GlassTint.layer` on the JDK: `glassTintColor` over clear glass is iOS's, and over regular glass keeps its own rule. */
public final class GlassTintTest {
    private static int checks;

    /** The tint over glass showing gray `glass`, as the shader lays it: every channel within 3 of `want`. */
    private static void shows(String name, int tint, boolean clear, boolean night, int glass, int... want) {
        float[] t = GlassTint.layer(tint, clear, night);
        float c = glass / 255f, alpha = (tint >>> 24) / 255f;
        for (int i = 0; i < 3; i++) {
            float layer = Math.max(0, Math.min(1.078f, t[i] + t[i + 3] * c + t[6] * c));
            float shown = 255 * Math.min(1, c + (layer - c) * alpha);
            if (!(Math.abs(shown - want[i]) <= 3)) {
                throw new AssertionError(name + " over " + glass + ": channel " + i + " is " + shown + ", not " + want[i]);
            }
            checks++;
        }
    }

    public static void main(String[] args) {
        // Clear glass is 32 over black, 137 over #6e6e6e and 255 over white; the colors are the iOS 27 simulator's.
        shows("blue", 0x803b82f6, true, false, 32, 16, 49, 111);
        shows("blue", 0x803b82f6, true, false, 137, 81, 116, 176);
        shows("blue", 0x803b82f6, true, true, 255, 156, 192, 250);
        shows("green", 0x4d34c759, true, false, 32, 28, 60, 36);
        shows("green", 0x4d34c759, true, false, 137, 107, 144, 116);
        shows("white", 0x80ffffff, true, false, 32, 141, 141, 141);
        shows("white", 0x80ffffff, true, true, 137, 206, 206, 206);
        shows("black", 0x80000000, true, false, 32, 16, 16, 16);
        shows("black", 0x80000000, true, false, 255, 135, 135, 135);
        // Not quite gray: a color.
        shows("off-white", 0x80f0f0f5, true, false, 32, 74, 74, 101);
        // Regular glass: 40 % of the tint plus 60 % by the body's lightness in the light appearance, the tint in the dark one.
        shows("regular", 0xff3b82f6, false, false, 0, 24, 52, 98);
        shows("regular", 0xff3b82f6, false, false, 255, 59, 130, 246);
        shows("regular, dark", 0xff3b82f6, false, true, 0, 59, 130, 246);
        System.out.println("GlassTintTest: " + checks + " checks passed");
    }
}
