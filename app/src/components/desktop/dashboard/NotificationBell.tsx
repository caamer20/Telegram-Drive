import { lazy, useRef, useState } from 'react';
import { Bell } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useSync } from '../../../context/SyncContext';
import { needsAttention } from '../../../services/transferAttention';
import type { QueueItem, DownloadItem } from '../../../types';
import { IconButton } from '../../ui';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';

const NotificationCenter = lazy(() => import('./NotificationCenter'));

export interface NotificationBellProps {
  ownerId: string;
  uploads: QueueItem[];
  downloads: DownloadItem[];
  onOpenActivity: () => void;
  onOpenOffline: (pack?: {ownerId:string; id:string}) => void;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function NotificationBell(props: NotificationBellProps) {
  return <OwnedBell key={props.ownerId} {...props} />;
}

function OwnedBell(props: NotificationBellProps) {
  const { t } = useTranslation();
  const sync = useSync();
  const { open, onOpenChange: setOpen } = props;
  const [unread, setUnread] = useState<number | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  // No extra reads on startup. Mount the session model only on first use.
  const count = unread ?? ([...props.uploads,...props.downloads].filter(item =>
    item.ownerId === props.ownerId && needsAttention(item)).length
    + (sync.ownerId === props.ownerId ? sync.status.data?.conflicts ?? 0 : 0));
  const title = t('v5Activity.notifications');
  return <>
    <IconButton id="desktop-notifications" ref={button} aria-haspopup="dialog" aria-expanded={open}
      className="relative" label={count ? t('v5Activity.unreadTitle', {count}) : title}
      onClick={() => {button.current?.focus(); setOpen(true);}}>
      <Bell className="h-4 w-4" aria-hidden="true"/>
      {count > 0 && <span aria-hidden="true" className="absolute -end-1 -top-1 rounded-full bg-app-accent px-1 text-badge font-semibold text-white">
        {count > 99 ? '99+' : count}
      </span>}
    </IconButton>
    {(open || unread !== null) && <LazyFeatureBoundary nonModal>
      <NotificationCenter {...props} onUnread={setUnread} onClose={() => setOpen(false)} />
    </LazyFeatureBoundary>}
  </>;
}
