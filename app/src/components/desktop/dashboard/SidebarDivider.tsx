import { useRef, type PointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { useSettings } from '../../../context/SettingsContext';
import { sidebarMode } from '../../../services/desktopLayout';
import './sidebarDivider.css';

export function SidebarDivider({ toggle }: { toggle: () => void }) {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const mode = sidebarMode(settings);
  const hidden = mode === 'hidden';
  const label = !hidden ? t('v5.hide') : settings.sidebarCollapsed
    ? t('v5.restoreCompact') : t('v5.restoreExpanded');
  const press = useRef<{ id: number; x: number; y: number; cancelled: boolean } | null>(null);
  const track = (event: PointerEvent) => {
    const start = press.current;
    if (start && start.id === event.pointerId && (event.type === 'pointercancel'
      || Math.hypot(event.clientX - start.x, event.clientY - start.y) > 6)) start.cancelled = true;
  };
  const Arrow = hidden ? ChevronRight : ChevronLeft;
  return <>
    <button className="drive-divider" type="button" aria-controls="drive-sidebar" aria-expanded={!hidden}
      aria-label={label} title={label}
      onPointerDown={event => {
        if (!event.isPrimary || event.button !== 0) return;
        press.current = { id:event.pointerId, x:event.clientX, y:event.clientY, cancelled:false };
        event.currentTarget.setPointerCapture(event.pointerId);
      }}
      onPointerMove={track} onPointerUp={track} onPointerCancel={track}
      onClick={event => {
        if (!event.detail || !press.current?.cancelled) {
          event.currentTarget.focus({ preventScroll: true });
          toggle();
        }
        press.current = null;
      }}>
      <span><Arrow aria-hidden="true" className="h-4 w-4 rtl:rotate-180" /></span>
    </button>
    <span className="sr-only" role="status">{t('v5.mode')} · {t('v5.' + mode)}</span>
  </>;
}
