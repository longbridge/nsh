package com.longbridge.nsh;

import java.util.Arrays;

/**
 * The stops a repeating gradient is drawn from ({@link Decor.Gradient#place}), as {@code nsh_core}'s
 * {@code Gradient::unrolled_stops} on macOS and iOS. Plain JDK, as the other tests here.
 */
public final class RepeatingGradientTest {
    private static final int RED = 0xffff0000, BLUE = 0xff0000ff, CLEAR = 0;

    public static void main(String[] args) {
        // Lines of a pixel every 24: a line that ends with a period ends with its last color, though the next
        // period starts there, or rounds to a hair before it.
        for (int periods = 1; periods < 100; periods++) {
            Decor.Gradient g = new Decor.Gradient();
            g.colors = new int[] {RED, RED, CLEAR, CLEAR};
            g.positions = new float[4];
            g.units = new int[] {2, 2, 2, 2};
            g.values = new float[] {0, 1, 1, 24};
            g.repeating = true;
            g.place(periods * 24, 1);
            int[] colors = new int[4 * periods];
            for (int i = 0; i < colors.length; i++) colors[i] = g.colors[i % 4];
            check(periods + " periods", Arrays.equals(g.drawnColors, colors));
        }
        // Cut inside a band, halfway from red to blue: the mix there at both ends.
        Decor.Gradient g = new Decor.Gradient();
        g.colors = new int[] {RED, BLUE};
        g.positions = new float[] {0.125f, 0.375f};
        g.repeating = true;
        g.place(100, 1);
        int last = g.drawnColors.length - 1;
        check("cut inside a band", g.drawnColors[0] == 0xff800080 && g.drawnColors[last] == 0xff800080);
        System.out.println("RepeatingGradientTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
