package com.longbridge.nsh;

/**
 * Where a solid underline goes ({@link TextLayouts.Decoration#underlineTop}): below the
 * descenders, as {@code nsh_core::TextDecoration::underline_top} places it.
 * Plain JDK, as the other tests here.
 */
public final class UnderlinePlacementTest {
    public static void main(String[] args) {
        // Roboto at 42 px (14 sp, density 3): the usual top (3.6 px down)
        // is above the bottom of `g` (8.8 px): moved a point (3 px, more
        // than the 2.6 px line) under it.
        check("moved below the descenders", TextLayouts.Decoration.underlineTop(3.6f, 2.6f, 8.8f, 3f) == 11.8f);
        check("a gap of the thickness when wider than a point", TextLayouts.Decoration.underlineTop(3.6f, 4f, 8.8f, 3f) == 12.8f);
        check("clear of them already: kept", TextLayouts.Decoration.underlineTop(14f, 2.6f, 8.8f, 3f) == 14f);
        check("no descenders (emoji): kept", TextLayouts.Decoration.underlineTop(3.6f, 2.6f, 0f, 3f) == 3.6f);
        System.out.println("UnderlinePlacementTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
