// Icons plugins may name for their toolbar buttons: `ICONS` in crates/duolo-plugin-api/src/manifest.rs, mapped to
// the Lucide components. Only these are bundled; pluginIcons.test.ts checks both lists stay the same.

import {
  Activity,
  Bell,
  BookOpen,
  Bug,
  Check,
  Clock,
  Cloud,
  Code,
  Coffee,
  Copy,
  Database,
  Download,
  ExternalLink,
  Eye,
  FileDiff,
  FlaskConical,
  Folder,
  Gamepad2,
  GitBranch,
  GitPullRequest,
  Globe,
  Heart,
  Lightbulb,
  Link,
  ListChecks,
  MessageSquare,
  Music,
  Play,
  Puzzle,
  RefreshCw,
  Rocket,
  Search,
  Send,
  Server,
  Settings,
  Sparkles,
  Star,
  Terminal,
  Upload,
  Wrench,
  X,
  Zap,
  type LucideIcon,
} from "lucide-react";

export const PLUGIN_ICONS: Readonly<Record<string, LucideIcon>> = {
  activity: Activity,
  bell: Bell,
  "book-open": BookOpen,
  bug: Bug,
  check: Check,
  clock: Clock,
  cloud: Cloud,
  code: Code,
  coffee: Coffee,
  copy: Copy,
  database: Database,
  download: Download,
  "external-link": ExternalLink,
  eye: Eye,
  "file-diff": FileDiff,
  "flask-conical": FlaskConical,
  folder: Folder,
  "gamepad-2": Gamepad2,
  "git-branch": GitBranch,
  "git-pull-request": GitPullRequest,
  globe: Globe,
  heart: Heart,
  lightbulb: Lightbulb,
  link: Link,
  "list-checks": ListChecks,
  "message-square": MessageSquare,
  music: Music,
  play: Play,
  "refresh-cw": RefreshCw,
  rocket: Rocket,
  search: Search,
  send: Send,
  server: Server,
  settings: Settings,
  sparkles: Sparkles,
  star: Star,
  terminal: Terminal,
  upload: Upload,
  wrench: Wrench,
  x: X,
  zap: Zap,
};

/** Shown when a name is unknown (a newer plugin on an older Duolo). */
export const FALLBACK_ICON: LucideIcon = Puzzle;

export function pluginIcon(name: string | null): LucideIcon {
  return (name != null && PLUGIN_ICONS[name]) || FALLBACK_ICON;
}

/** Theme colors an icon tile may take, so plugin themes recolor them too. */
const TONES = ["--write", "--review", "--pass", "--need", "--orange", "--danger", "--link", "--code", "--brand", "--review-soft"] as const;

/** Icons whose meaning suggests a color; the others get one from their name. */
const ICON_TONES: Readonly<Record<string, (typeof TONES)[number]>> = {
  "git-branch": "--write",
  "git-pull-request": "--review",
  eye: "--review",
  activity: "--pass",
  check: "--pass",
  "list-checks": "--pass",
  "book-open": "--need",
  bell: "--need",
  clock: "--link",
  search: "--brand",
  sparkles: "--code",
  bug: "--danger",
  x: "--danger",
  code: "--review-soft",
  terminal: "--review-soft",
  zap: "--orange",
  rocket: "--orange",
  wrench: "--code",
  database: "--write",
};

/** The color of an icon's tile: a CSS variable, the same for the same icon wherever it shows. */
export function iconTone(name: string | null): string {
  if (name && ICON_TONES[name]) return `var(${ICON_TONES[name]})`;
  let hash = 0;
  for (const c of name ?? "") hash = (hash * 31 + c.charCodeAt(0)) >>> 0;
  return `var(${TONES[hash % TONES.length]})`;
}
