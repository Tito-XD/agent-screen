package cafe.tito.agentscreen;

/** JVM checks for the native field. No Canvas, device, account or network needed. */
public final class DotAnimationCheck {
    // Pin a fixture from visuals/dot-matrix.json (Dots Engine, MIT + Commons Clause).
    private static DotAnimation.Field fixture() {
        DotAnimation.Ball[] balls = {
            new DotAnimation.Ball(.26, .45, 1, false, .32, 2, true),
            new DotAnimation.Ball(.22, .5, 1, true, .45, 1, false),
            new DotAnimation.Ball(.20, .35, -2, false, .5, -1, true)
        };
        DotAnimation.Field f = new DotAnimation.Field(3.2, .25, .7, .1, balls, .42, .6, .25);
        f.minRadius = .22;
        f.radiusRange = .4;
        f.minLight = .45;
        f.lightRange = .55;
        f.waitGlow = 1.2;
        f.waitBold = .25;
        f.addSegment(f.check, -.58, .02, -.16, .44, .135, .5, .25, .92);
        f.addSegment(f.check, -.16, .44, .60, -.42, .135, .5, .25, .92);
        f.addSegment(f.cross, -.5, -.5, .5, .5, .135, .5, .25, 1);
        f.addSegment(f.cross, .5, -.5, -.5, .5, .135, .5, .25, 1);
        return f;
    }

    // Reference hashes of all 137 center colors in row-major order, before rasterization.
    private static void expect(DotAnimation.Field f, String pattern, String state, long time,
                               boolean animate, int expected) {
        f.sample(DotAnimation.scene(pattern, state), time, animate);
        int actual = 1;
        for (int i = 0; i < f.count; i++) {
            if (!(f.light[i] >= f.base && f.light[i] <= 1)) throw new AssertionError("brightness");
            actual = 31 * actual + DotAnimation.rgb(0xfffd8103, 0xff0e100f, f.light[i]);
        }
        if (actual != expected) throw new AssertionError(pattern + "/" + state + " at " + time
            + "ms: " + Integer.toHexString(actual));
    }

    public static void main(String[] args) {
        DotAnimation.Field f = fixture();
        if (f.count != 137 || f.period != 3200 || f.x[68] != 6.5f || f.y[68] != 6.5f)
            throw new AssertionError("13x13 lattice");
        for (String pattern : new String[]{"agent_status", "thinking"}) {
            if (!DotAnimation.animated(pattern, "working")) throw new AssertionError("working");
            expect(f, pattern, "working", 0, true, 0xc66cf8c0);
            expect(f, pattern, "working", 17, true, 0x1cb402e0);
            expect(f, pattern, "working", 3199, true, 0x53bd98c0);
            expect(f, pattern, "working", 3200, true, 0xc66cf8c0);
            expect(f, pattern, "working", 3217, true, 0x1cb402e0);
            expect(f, pattern, "working", 800, true, 0xe3fcf5d7);
            expect(f, pattern, "working", 0, false, 0xe3fcf5d7);
            expect(f, pattern, "working", 1600, false, 0xe3fcf5d7);
        }
        for (String state : new String[]{"approval", "question", "waiting"}) {
            if (!DotAnimation.animated("agent_status", state) || DotAnimation.animated("thinking", state))
                throw new AssertionError(state);
            expect(f, "agent_status", state, 0, true, 0xa6dcb3ac);
            expect(f, "agent_status", state, 1600, true, 0xbe72b4aa);
            expect(f, "thinking", state, 1600, true, 0xfc3e252d);
        }
        for (String state : new String[]{"done", "error", "idle", "unknown"}) {
            if (DotAnimation.animated("agent_status", state)) throw new AssertionError(state);
            int expected = state.equals("done") ? 0xbfdb32c2 : state.equals("error") ? 0x980310ba : 0xfc3e252d;
            expect(f, "agent_status", state, 0, true, expected);
            expect(f, "agent_status", state, 1267, true, expected);
            expect(f, "thinking", state, 1267, true, 0xfc3e252d);
        }
        System.out.println("PASS: Android native dots, 137 centers, continuous and frozen phases, observed states");
    }
}
