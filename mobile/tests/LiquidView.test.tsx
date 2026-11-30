import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { LiquidView } from "@/ui/LiquidView";

const runtime = vi.hoisted(() => ({
  os: "android",
  blur: {} as {
    blurTarget?: unknown;
    blurMethod?: string;
    intensity?: number;
    style?: unknown[];
  },
}));
vi.mock("expo-blur", () => ({
  BlurView: (props: typeof runtime.blur & { children?: ReactNode }) => {
    runtime.blur = props;
    return <div>{props.children}</div>;
  },
}));
vi.mock("expo-glass-effect", () => ({
  isLiquidGlassAvailable: () => false,
  GlassView: () => null,
}));
vi.mock("expo-haptics", () => ({ impactAsync: vi.fn() }));
vi.mock("expo-linear-gradient", () => ({
  LinearGradient: ({ children }: { children?: ReactNode }) => (
    <div>{children}</div>
  ),
}));
vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return runtime.os;
    },
  },
  StyleSheet: { hairlineWidth: 1 },
  Pressable: () => null,
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  },
  Easing: { out: vi.fn(), cubic: vi.fn() },
  useSharedValue: (value: number) => ({ get: () => value }),
  useAnimatedStyle: () => ({}),
}));
vi.mock("@/ui/theme", () => ({
  useScheme: () => "dark",
  withAlpha: (color: string, alpha: number) => `${color}:${alpha}`,
  themedStyles: (fn: (colors: { surface: string }) => object) => () =>
    fn({ surface: "surface" }),
}));
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  runtime.os = "android";
  root = createRoot(document.createElement("div"));
});
afterEach(() => act(() => root.unmount()));
it("draws the solid fallback surface on Android and iOS, never a sampled blur", () => {
  for (const os of ["android", "ios"]) {
    runtime.os = os;
    act(() =>
      root.render(
        <LiquidView>
          <span>Input</span>
        </LiquidView>,
      ),
    );
    // A sampled blur comes back blank on some Android GPUs (#23).
    expect(runtime.blur.blurTarget).toBeUndefined();
    expect(runtime.blur.blurMethod).toBeUndefined();
    expect(runtime.blur.intensity).toBe(30);
    expect(runtime.blur.style).not.toContainEqual({
      backgroundColor: "surface:0.45",
    });
  }
});
