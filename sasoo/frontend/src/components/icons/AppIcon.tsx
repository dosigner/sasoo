import type { LucideProps } from 'lucide-react';
import {
  AlertCircle,
  AlertTriangle,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  BarChart3,
  BookA,
  BookOpen,
  Bot,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  ChevronsDownUp,
  ChevronsUpDown,
  Circle,
  ClipboardList,
  Clock3,
  Code2,
  Copy,
  Cpu,
  DollarSign,
  Download,
  ExternalLink,
  Eye,
  EyeOff,
  FileSearch,
  FileText,
  Filter,
  FlaskConical,
  FolderDown,
  FolderOpen,
  GitBranch,
  Grid2x2,
  Home,
  ImageIcon,
  Info,
  KeyRound,
  LayoutGrid,
  List,
  Loader2,
  Maximize2,
  MessageSquareText,
  Microscope,
  Minus,
  Moon,
  MoreHorizontal,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  Send,
  Settings,
  Sparkles,
  Square,
  Sun,
  Table2,
  Tag,
  Target,
  Trash2,
  Upload,
  UserRound,
  Wand2,
  X,
} from 'lucide-react';

export type AppIconName =
  | 'home'
  | 'upload'
  | 'library'
  | 'terminology'
  | 'agents'
  | 'profile'
  | 'settings'
  | 'workbench'
  | 'back'
  | 'panel-open'
  | 'panel-close'
  | 'summary'
  | 'figures'
  | 'tables'
  | 'recipe'
  | 'experiment'
  | 'search'
  | 'grid'
  | 'list'
  | 'filter'
  | 'chevron-down'
  | 'chevron-up'
  | 'chevron-left'
  | 'chevron-right'
  | 'chevrons-down-up'
  | 'chevrons-up-down'
  | 'more'
  | 'document'
  | 'delete'
  | 'clock'
  | 'tag'
  | 'close'
  | 'success'
  | 'success-circle'
  | 'error'
  | 'warning'
  | 'info'
  | 'save'
  | 'key'
  | 'eye'
  | 'eye-off'
  | 'folder'
  | 'folder-down'
  | 'sun'
  | 'moon'
  | 'dollar'
  | 'sparkles'
  | 'arrow-right'
  | 'arrow-down'
  | 'chat'
  | 'download'
  | 'copy'
  | 'minimize'
  | 'plus'
  | 'maximize'
  | 'restore'
  | 'play'
  | 'stop'
  | 'spinner'
  | 'refresh'
  | 'rotate-ccw'
  | 'send'
  | 'bar-chart'
  | 'cpu'
  | 'git-branch'
  | 'code'
  | 'wand'
  | 'palette'
  | 'circle'
  | 'external-link'
  | 'target';

export type AppIconTier = 'sm' | 'md' | 'lg' | 'empty';

export const APP_ICON_TIER_CLASS: Record<AppIconTier, string> = {
  sm: 'h-3.5 w-3.5',
  md: 'h-4 w-4',
  lg: 'h-5 w-5',
  empty: 'h-6 w-6',
};

export interface AppIconProps extends Omit<LucideProps, 'ref'> {
  name: AppIconName;
  /** Optical 3-tier size shorthand: sm (14px), md (16px), lg (20px), empty (24px). */
  tier?: AppIconTier;
  /** Subtle duotone fill cue reserved for active sidebar navigation items. */
  active?: boolean;
}

const ICON_MAP = {
  home: Home,
  upload: Upload,
  library: BookOpen,
  terminology: BookA,
  // agents는 분석 에이전트(AI), profile은 사용자 자신이다. 같은 아이콘을 쓰지 않는다.
  agents: Bot,
  profile: UserRound,
  settings: Settings,
  workbench: Microscope,
  back: ArrowLeft,
  'panel-open': PanelLeftOpen,
  'panel-close': PanelLeftClose,
  summary: FileSearch,
  figures: ImageIcon,
  tables: Table2,
  recipe: ClipboardList,
  experiment: FlaskConical,
  search: Search,
  grid: LayoutGrid,
  list: List,
  filter: Filter,
  'chevron-down': ChevronDown,
  'chevron-up': ChevronUp,
  'chevron-left': ChevronLeft,
  'chevron-right': ChevronRight,
  'chevrons-down-up': ChevronsDownUp,
  'chevrons-up-down': ChevronsUpDown,
  more: MoreHorizontal,
  document: FileText,
  delete: Trash2,
  clock: Clock3,
  tag: Tag,
  close: X,
  success: Check,
  'success-circle': CheckCircle2,
  error: AlertCircle,
  warning: AlertTriangle,
  info: Info,
  save: Save,
  key: KeyRound,
  eye: Eye,
  'eye-off': EyeOff,
  folder: FolderOpen,
  'folder-down': FolderDown,
  sun: Sun,
  moon: Moon,
  dollar: DollarSign,
  sparkles: Sparkles,
  'arrow-right': ArrowRight,
  'arrow-down': ArrowDown,
  chat: MessageSquareText,
  download: Download,
  copy: Copy,
  minimize: Minus,
  plus: Plus,
  maximize: Maximize2,
  restore: Grid2x2,
  play: Play,
  stop: Square,
  spinner: Loader2,
  refresh: RefreshCw,
  'rotate-ccw': RotateCcw,
  send: Send,
  'bar-chart': BarChart3,
  cpu: Cpu,
  'git-branch': GitBranch,
  code: Code2,
  wand: Wand2,
  palette: Palette,
  circle: Circle,
  'external-link': ExternalLink,
  target: Target,
} satisfies Record<AppIconName, React.ComponentType<LucideProps>>;

const LARGE_SIZE_CLASS = /\b(?:h|w)-(?:5|6|7|8|9|10|12)\b/;

function isLargeIcon(tier: AppIconTier | undefined, size: LucideProps['size'], className: string | undefined): boolean {
  if (tier === 'lg' || tier === 'empty') return true;
  if (typeof size === 'number' && size >= 20) return true;
  if (typeof size === 'string' && Number.parseFloat(size) >= 20) return true;
  return Boolean(className && LARGE_SIZE_CLASS.test(className));
}

export default function AppIcon({
  name,
  tier,
  active = false,
  className,
  size,
  strokeWidth,
  style,
  fill,
  fillOpacity,
  'aria-hidden': ariaHidden,
  ...props
}: AppIconProps) {
  const Icon = ICON_MAP[name];
  const large = isLargeIcon(tier, size, className);
  const resolvedStroke = strokeWidth ?? (large ? 1.5 : 1.65);
  const resolvedClassName = [tier ? APP_ICON_TIER_CLASS[tier] : null, className].filter(Boolean).join(' ') || undefined;
  const resolvedAriaHidden = props['aria-label'] ? ariaHidden : (ariaHidden ?? true);
  const resolvedStyle = strokeWidth === undefined && !large
    ? { strokeWidth: 'var(--icon-stroke, 1.65)', ...style }
    : style;

  return (
    <Icon
      className={resolvedClassName}
      size={size}
      strokeWidth={resolvedStroke}
      style={resolvedStyle}
      fill={fill ?? (active ? 'currentColor' : 'none')}
      fillOpacity={fillOpacity ?? (active ? 0.18 : undefined)}
      aria-hidden={resolvedAriaHidden}
      {...props}
    />
  );
}
