package cafe.tito.agentscreen;

/** Motion is tied to the monotonic clock, independent of frame rate and metadata arrival. */
public final class SkyAnimationCheck {
    private static void near(double value, double expected) {
        if (!(Math.abs(value - expected) < 1e-8)) throw new AssertionError(value + " vs " + expected);
    }

    public static void main(String[] args) {
        near(SkyAnimation.cloudX(0, 0, 1), -42);
        near(SkyAnimation.cloudX(0, 1, 1), -40.9);
        near(SkyAnimation.cloudX(0, 40, -1), 229);
        near(SkyAnimation.cloudX(2, 100, -.5), -36);
        near(SkyAnimation.cloudX(4, 0, 1), 121);
        for (int i = 0; i < 18; i++) {
            double t = 12345.678;
            double current = SkyAnimation.shimmer(i, t);
            if (current < 0 || current > 1) throw new AssertionError("brightness");
            near(SkyAnimation.shimmer(i, t + 6 + i % 7), current);
        }
        near(SkyAnimation.meteorPhase(42.999), -1);
        near(SkyAnimation.meteorPhase(43), 0);
        near(SkyAnimation.meteorPhase(43.9), .5);
        near(SkyAnimation.meteorPhase(44.801), -1);
        near(SkyAnimation.meteorPhase(163.9), .5);
        System.out.println("PASS: local sky, cloud drift, reverse wind, star and meteor timing");
    }
}
