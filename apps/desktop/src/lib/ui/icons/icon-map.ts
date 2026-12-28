import type { Component } from 'svelte'
import IconArchive from '~icons/lucide/archive'
import IconAppWindow from '~icons/lucide/app-window'
import IconArchiveRestore from '~icons/lucide/archive-restore'
import IconArrowDown from '~icons/lucide/arrow-down'
import IconArrowLeft from '~icons/lucide/arrow-left'
import IconArrowRight from '~icons/lucide/arrow-right'
import IconArrowUp from '~icons/lucide/arrow-up'
import IconArrowLeftRight from '~icons/lucide/arrow-left-right'
import IconBot from '~icons/lucide/bot'
import IconChartNoAxesColumn from '~icons/lucide/chart-no-axes-column'
import IconCheck from '~icons/lucide/check'
import IconChevronDown from '~icons/lucide/chevron-down'
import IconChevronRight from '~icons/lucide/chevron-right'
import IconChevronUp from '~icons/lucide/chevron-up'
import IconChevronsUpDown from '~icons/lucide/chevrons-up-down'
import IconCircle from '~icons/lucide/circle'
import IconCircleAlert from '~icons/lucide/circle-alert'
import IconCircleCheck from '~icons/lucide/circle-check'
import IconCircleDashed from '~icons/lucide/circle-dashed'
import IconCircleDot from '~icons/lucide/circle-dot'
import IconCircleQuestionMark from '~icons/lucide/circle-question-mark'
import IconCirclePause from '~icons/lucide/circle-pause'
import IconCircleSlash from '~icons/lucide/circle-slash'
import IconCircleX from '~icons/lucide/circle-x'
import IconClock from '~icons/lucide/clock'
import IconCopy from '~icons/lucide/copy'
import IconDatabaseX from '~icons/lucide/database-x'
import IconDot from '~icons/lucide/dot'
import IconEllipsis from '~icons/lucide/ellipsis'
import IconEqual from '~icons/lucide/equal'
import IconEqualNot from '~icons/lucide/equal-not'
import IconCornerDownLeft from '~icons/lucide/corner-down-left'
import IconEye from '~icons/lucide/eye'
import IconEyeOff from '~icons/lucide/eye-off'
import IconFile from '~icons/lucide/file'
import IconFileArchive from '~icons/lucide/file-archive'
import IconFilePlus from '~icons/lucide/file-plus'
import IconFolder from '~icons/lucide/folder'
import IconFolderInput from '~icons/lucide/folder-input'
import IconFolderOpen from '~icons/lucide/folder-open'
import IconFolderPlus from '~icons/lucide/folder-plus'
import IconGauge from '~icons/lucide/gauge'
import IconGitBranch from '~icons/lucide/git-branch'
import IconGitCommitHorizontal from '~icons/lucide/git-commit-horizontal'
import IconGitFork from '~icons/lucide/git-fork'
import IconGlobe from '~icons/lucide/globe'
import IconGripVertical from '~icons/lucide/grip-vertical'
import IconHeart from '~icons/lucide/heart'
import IconHistory from '~icons/lucide/history'
import IconHourglass from '~icons/lucide/hourglass'
import IconHouse from '~icons/lucide/house'
import IconInfo from '~icons/lucide/info'
import IconKey from '~icons/lucide/key'
import IconLink from '~icons/lucide/link'
import IconList from '~icons/lucide/list'
import IconListChecks from '~icons/lucide/list-checks'
import IconLock from '~icons/lucide/lock'
import IconMenu from '~icons/lucide/menu'
import IconMail from '~icons/lucide/mail'
import IconMessagesSquare from '~icons/lucide/messages-square'
import IconMonitor from '~icons/lucide/monitor'
import IconMoon from '~icons/lucide/moon'
import IconMoreHorizontal from '~icons/lucide/more-horizontal'
import IconPaperclip from '~icons/lucide/paperclip'
import IconPause from '~icons/lucide/pause'
import IconPencil from '~icons/lucide/pencil'
import IconPin from '~icons/lucide/pin'
import IconPinOff from '~icons/lucide/pin-off'
import IconPlay from '~icons/lucide/play'
import IconPlus from '~icons/lucide/plus'
import IconRefreshCw from '~icons/lucide/refresh-cw'
import IconRotateCcw from '~icons/lucide/rotate-ccw'
import IconRotateCw from '~icons/lucide/rotate-cw'
import IconSearch from '~icons/lucide/search'
import IconSearchSlash from '~icons/lucide/search-slash'
import IconServer from '~icons/lucide/server'
import IconSettings from '~icons/lucide/settings'
import IconShieldCheck from '~icons/lucide/shield-check'
import IconShieldOff from '~icons/lucide/shield-off'
import IconSmartphone from '~icons/lucide/smartphone'
import IconSparkles from '~icons/lucide/sparkles'
import IconDownload from '~icons/lucide/download'
import IconStar from '~icons/lucide/star'
import IconStarOff from '~icons/lucide/star-off'
import IconSquare from '~icons/lucide/square'
import IconSun from '~icons/lucide/sun'
import IconTag from '~icons/lucide/tag'
import IconTrash2 from '~icons/lucide/trash-2'
import IconTriangleAlert from '~icons/lucide/triangle-alert'
import IconUnplug from '~icons/lucide/unplug'
import IconUser from '~icons/lucide/user'
import IconX from '~icons/lucide/x'
import IconZap from '~icons/lucide/zap'
import BucketIcon from './BucketIcon.svelte'
import EjectIcon from './EjectIcon.svelte'
import MonitorFilledIcon from './MonitorFilledIcon.svelte'
import PackageBadgeIcon from './PackageBadgeIcon.svelte'
import ZipBadgeIcon from './ZipBadgeIcon.svelte'

/**
 * The single registry of every inline glyph the app renders through `<Icon>`. Keys are the glyph
 * names (`<Icon name="triangle-alert" />`); values are Svelte components. Most are Lucide glyphs
 * (via `unplugin-icons`); a few are custom (`bucket`, `eject`, `monitor-filled`, and the full-color `zip-badge` and `package-badge`, which ignore
 * `currentColor`) where Lucide has no equivalent, authored as
 * local `.svelte` components with the same `<svg {...rest}>` shape so they're interchangeable.
 *
 * Adding a glyph: import it here and add one entry. Everything else (the `IconName` union, the
 * Debug "Graphics" catalog, the no-raw-lucide-import lint) keys off this object, so this stays the
 * one place that grows. Pick names from the Lucide set for visual cohesion (see
 * `docs/guides/icons.md`).
 */
export const ICON_COMPONENTS = {
  archive: IconArchive,
  'app-window': IconAppWindow,
  'archive-restore': IconArchiveRestore,
  'arrow-down': IconArrowDown,
  'arrow-left': IconArrowLeft,
  'arrow-right': IconArrowRight,
  'arrow-up': IconArrowUp,
  'arrow-left-right': IconArrowLeftRight,
  bot: IconBot,
  bucket: BucketIcon,
  'chart-no-axes-column': IconChartNoAxesColumn,
  check: IconCheck,
  'chevron-down': IconChevronDown,
  'chevron-right': IconChevronRight,
  'chevron-up': IconChevronUp,
  'chevrons-up-down': IconChevronsUpDown,
  circle: IconCircle,
  'circle-alert': IconCircleAlert,
  'circle-check': IconCircleCheck,
  'circle-dashed': IconCircleDashed,
  'circle-dot': IconCircleDot,
  'circle-question-mark': IconCircleQuestionMark,
  'circle-pause': IconCirclePause,
  'circle-slash': IconCircleSlash,
  'circle-x': IconCircleX,
  clock: IconClock,
  copy: IconCopy,
  'database-x': IconDatabaseX,
  dot: IconDot,
  'corner-down-left': IconCornerDownLeft,
  eject: EjectIcon,
  ellipsis: IconEllipsis,
  eye: IconEye,
  'eye-off': IconEyeOff,
  equal: IconEqual,
  'equal-not': IconEqualNot,
  file: IconFile,
  'file-archive': IconFileArchive,
  'file-plus': IconFilePlus,
  folder: IconFolder,
  'folder-input': IconFolderInput,
  'folder-open': IconFolderOpen,
  'folder-plus': IconFolderPlus,
  gauge: IconGauge,
  'git-branch': IconGitBranch,
  'git-commit-horizontal': IconGitCommitHorizontal,
  'git-fork': IconGitFork,
  globe: IconGlobe,
  'grip-vertical': IconGripVertical,
  heart: IconHeart,
  history: IconHistory,
  hourglass: IconHourglass,
  house: IconHouse,
  info: IconInfo,
  key: IconKey,
  link: IconLink,
  list: IconList,
  'list-checks': IconListChecks,
  lock: IconLock,
  menu: IconMenu,
  mail: IconMail,
  'messages-square': IconMessagesSquare,
  monitor: IconMonitor,
  'monitor-filled': MonitorFilledIcon,
  moon: IconMoon,
  'more-horizontal': IconMoreHorizontal,
  'package-badge': PackageBadgeIcon,
  paperclip: IconPaperclip,
  pause: IconPause,
  pencil: IconPencil,
  pin: IconPin,
  'pin-off': IconPinOff,
  play: IconPlay,
  plus: IconPlus,
  'refresh-cw': IconRefreshCw,
  'rotate-ccw': IconRotateCcw,
  'rotate-cw': IconRotateCw,
  search: IconSearch,
  'search-slash': IconSearchSlash,
  server: IconServer,
  settings: IconSettings,
  'shield-check': IconShieldCheck,
  'shield-off': IconShieldOff,
  smartphone: IconSmartphone,
  sparkles: IconSparkles,
  download: IconDownload,
  square: IconSquare,
  star: IconStar,
  'star-off': IconStarOff,
  sun: IconSun,
  tag: IconTag,
  'trash-2': IconTrash2,
  'triangle-alert': IconTriangleAlert,
  unplug: IconUnplug,
  user: IconUser,
  x: IconX,
  zap: IconZap,
  'zip-badge': ZipBadgeIcon,
} satisfies Record<string, Component>

export type IconName = keyof typeof ICON_COMPONENTS
