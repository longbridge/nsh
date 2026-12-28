package com.longbridge.nsh;

/**
 * Gradient geometry: corner angles and explicit radii. Plain JDK, as the other tests here.
 */
public final class CornerGradientTest {
    public static void main(String[] args) {
        // `to top right` in a 200 x 100 box, as browsers draw it: only a square makes it 45 degrees.
        check("wide, top right", Math.abs(Decor.Gradient.cornerAngle(true, false, 200, 100) - 26.565f) < 1e-3f);
        for (float[] box : new float[][] {{200, 100}, {100, 200}, {100, 100}}) {
            float w = box[0], h = box[1];
            for (boolean right : new boolean[] {false, true}) {
                for (boolean bottom : new boolean[] {false, true}) {
                    String what = w + " x " + h + (bottom ? " bottom" : " top") + (right ? " right" : " left");
                    double rad = Math.toRadians(Decor.Gradient.cornerAngle(right, bottom, w, h));
                    double dx = Math.sin(rad), dy = -Math.cos(rad);
                    check(what + ": into its quadrant", dx > 0 == right && dy > 0 == bottom);
                    // Perpendicular to the diagonal through the other two corners.
                    double across = dx * w + dy * (right == bottom ? -h : h);
                    check(what + ": perpendicular, " + across, Math.abs(across) < 1e-3);
                }
            }
        }
        radialSizes();
        System.out.println("CornerGradientTest: ok");
    }

    private static void radialSizes() {
        Decor.Gradient g = new Decor.Gradient();
        java.nio.ByteBuffer b = java.nio.ByteBuffer.allocate(32).order(java.nio.ByteOrder.LITTLE_ENDIAN);
        // Legacy keywords end at the center. The next word is the repeating flag.
        b.putInt(1).putInt(3).putFloat(0.5f).putFloat(0.25f).putInt(1).flip();
        g.readRadial(b, 3);
        check("keyword size", g.circle && g.size == 3 && g.y == 0.25f && b.getInt() == 1);
        // 25% 10px: resizing affects only the fraction; density affects only the length.
        b.clear().putInt(0).putInt(4).putFloat(0.5f).putFloat(0.5f);
        b.putInt(1).putFloat(0.25f).putInt(0).putFloat(10).flip();
        g.readRadial(b, 3);
        check("explicit radii", !g.circle && !b.hasRemaining() && g.radiusX(200) == 50 && g.radiusY(100) == 30);
        check("resized", g.radiusX(400) == 100 && g.radiusY(200) == 30);
        b.clear().putInt(0).putInt(4).putFloat(0.5f).putFloat(0.5f);
        b.putInt(0).putFloat(0).putInt(1).putFloat(0.75f).flip();
        g.readRadial(b, 3);
        check("zero and percentage", g.radiusX(200) > 0 && g.radiusY(100) == 75);
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
