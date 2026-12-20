# DeepRust Design System

DeepRust follows an **industrial, zero-slop** visual language inspired by DeepCool's hardware chassis aesthetic — flat matte tinted neutrals paired with **Rust Orange** instead of DeepCool's teal.

## Core Principles

1. **Zero gradients & zero neon glows** — all surfaces, bars, borders, and controls are solid matte fills.
2. **No pure `#000000` or `#FFFFFF`** — neutrals are subtly warm-tinted toward the Rust Orange hue (`~42°` in OKLCH).
3. **High contrast & sharp hierarchy** — use typography weight, scale, and generous negative space instead of decorative boxes or badges.
4. **Zero duplication & plain copy** — every label on a screen or poster must communicate distinct, immediately readable information without jargon.

## Color Palettes

### Dark Theme (Default)

| Token | OKLCH | Hex | Usage |
|---|---|---|---|
| `bg` | `oklch(16.5% 0.008 42)` | `#110e0c` | Main window / canvas background |
| `card` | `oklch(20.5% 0.009 42)` | `#191513` | Cards, status bars |
| `card_border` | `oklch(30% 0.012 42)` | `#2f2926` | Hairline borders & dividers |
| `panel_bg` | `oklch(14% 0.008 42)` | `#0c0a09` | Recessed 7-segment display bezel |
| `btn_bg` | `oklch(24% 0.010 42)` | `#221d1a` | Secondary buttons & chips |
| `btn_hover` | `oklch(29% 0.012 42)` | `#2f2824` | Hover state for secondary controls |
| `accent` | `oklch(62% 0.185 38)` | `#d95826` | Primary Rust Orange accent |
| `accent_bright` | `oklch(68% 0.195 38)` | `#ef6c34` | Active digits, highlights, hover accent |
| `on_accent` | `oklch(98% 0.005 55)` | `#fbf7f4` | Text on accent fills |
| `text` | `oklch(95% 0.006 50)` | `#f2eeea` | Primary text |
| `text_dim` | `oklch(68% 0.012 45)` | `#a39891` | Secondary text |
| `text_muted` | `oklch(50% 0.012 45)` | `#6b625d` | Subtle labels |
| `amber` | — | `#e08e26` | Warning / elevation notice |
| `red` | — | `#d9483b` | Critical temperature / error |
| `green` | — | `#2e9e6e` | Live connection / saved confirmation |

### Light Theme

| Token | OKLCH | Hex | Usage |
|---|---|---|---|
| `bg` | `oklch(95.5% 0.006 55)` | `#f4f0ec` | Main window background |
| `card` | `oklch(97.8% 0.004 55)` | `#faf7f4` | Cards, status bars |
| `card_border` | `oklch(87% 0.012 50)` | `#dcd4cd` | Hairline borders & dividers |
| `panel_bg` | `oklch(90% 0.008 48)` | `#e6dfd9` | Matte light LCD-style display preview bezel |
| `btn_bg` | `oklch(91.5% 0.009 50)` | `#e9e2dc` | Secondary buttons & chips |
| `btn_hover` | `oklch(87% 0.011 50)` | `#ddd4cc` | Hover state for secondary controls |
| `accent` | `oklch(55% 0.175 36)` | `#c44818` | Accessible deep Rust Orange |
| `accent_bright` | `oklch(68% 0.195 38)` | `#ef6c34` | Lit 7-segment accents inside dark bezel |
| `on_accent` | `oklch(98% 0.005 55)` | `#fbf7f4` | Text on accent fills |
| `text` | `oklch(20% 0.010 40)` | `#1b1614` | Primary text |
| `text_dim` | `oklch(44% 0.012 45)` | `#5a5049` | Secondary text |
| `text_muted` | `oklch(59% 0.012 45)` | `#877b73` | Subtle labels |
| `amber` | — | `#b86a0c` | Warning / elevation notice |
| `red` | — | `#c23429` | Critical temperature / error |
| `green` | — | `#1c7d54` | Live connection / saved confirmation |

### DeepCool Comparison Baseline (for marketing / benchmarks only)

When comparing **DeepRust** side-by-side against official **DeepCool** software, use DeepCool's own charcoal + teal (`oklch(15% 0.009 195)` background, `oklch(60% 0.115 190)` / `#12807f` accent) strictly on the DeepCool side so the visual contrast matches both brands authentically.

## Typography

- **Primary UI font:** **`Barlow`** (`SIL OFL 1.1`) — zero-bloat system lookup first (no bundled font bytes required).
  - Windows lookup order: `Barlow-Regular.ttf` → `Barlow-Medium.ttf` → `Barlow-SemiBold.ttf` → `Segoe UI` → `Arial` → `Calibri` → `Consolas`.
  - Linux lookup order: `Barlow-Regular.ttf` (standard font dirs) → `DejaVu Sans` → `Liberation Sans` → `Noto Sans` → `Adwaita Sans` → `Ubuntu`.
- **Numeric / telemetry readouts & posters:** tabular monospace (`Cascadia Mono` / `Consolas` / system mono) with `tabular-nums` so updating values never jitter.
- **Display preview:** crisp custom 7-segment SDF renderer matching physical DeepCool Digital panels.

## Configuration

Users switch themes via the **`Theme: Auto / Dark / Light`** button in `deeprust-gui` or by editing `config.toml`:

```toml
theme = "system" # "system" (default, follows OS), "dark", or "light"
```
