import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { ArrowUpDown, FolderSync, HardDrive, X } from 'lucide-react';
import { useModalFocus } from '../../../hooks/useModalFocus';
import { useActionScope } from '../../../hooks/useActionScope';
import { useSync } from '../../../context/SyncContext';
import { getCurrentAccountId } from '../../../services/currentAccount';
import { readTransferActivity, protectedActivityMetadata, type ActivityJob } from '../../../services/transferActivity';
import { listDesktopTransfers, transferJobToDownloadItem, transferJobToUploadItem } from '../../../services/desktopTransferEngine';
import { type OfflinePack, readOfflinePacks } from '../../../services/offlinePacks';
import { focusTransfer, needsAttention, type TransferItem } from '../../../services/transferAttention';
import { transferError } from '../../../services/transferError';
import { reviewSyncConflicts } from '../sync/SyncDashboard';
import { Button, IconButton } from '../../ui';
import type { NotificationBellProps } from './NotificationBell';

type Source = 'transfer' | 'sync' | 'offline';
type Notice = {
  source: Source;
  key: string;
  status: string;
  urgent: boolean;
  time: number;
  direction?: 'upload' | 'download';
  id?: string;
  problem?: {reason?: string; errorCategory?: ActivityJob['errorCategory']};
  live?: boolean;
};
type Props = NotificationBellProps & {
  open: boolean;
  onUnread: (count: number) => void;
  onClose: () => void;
};

const sources = ['transfer','sync','offline'] as const;
const historyLimit = 100;
const jobKey = (direction: string, id: string) => JSON.stringify(['transfer', direction, id]);
const syncKey = (pair: number, path: string) => JSON.stringify(['sync', pair, path]);

function transferNotice(item: TransferItem, live: boolean, time?: number): Notice | null {
  const urgent = needsAttention(item);
  if (!urgent && item.status !== 'success' && item.status !== 'cancelled') return null;
  const direction = 'filename' in item ? 'download' : 'upload';
  const status = 'filename' in item && item.downloadOutcome === 'skipped' ? 'skipped'
    : item.status === 'error' ? 'failed' : item.status === 'success' ? 'completed' : item.status;
  return {
    source:'transfer', key:jobKey(direction,item.id), id:item.id, direction,
    status:item.persistencePending ? 'persistence' : status, urgent, live, time:time ?? item.createdAt ?? 0,
    problem:{reason:item.reason,errorCategory:item.errorCategory},
  };
}

// Retain only allowlisted status metadata. This list needs no file names, paths,
// credential handles, account labels, URLs, raw errors, thumbnails or file sizes.
function historicalNotice(job: ActivityJob) {
  const row = job.direction === 'upload' ? transferJobToUploadItem(job) : transferJobToDownloadItem(job);
  const notice = transferNotice(row,false,job.updatedAt);
  if (notice && protectedActivityMetadata(job)) notice.problem = undefined;
  return notice;
}

function packNotices(packs: OfflinePack[]): Notice[] {
  return packs.flatMap(pack => {
    const urgent = pack.status === 'error' || pack.status === 'waiting';
    if (!urgent && pack.status !== 'ready') return [];
    return [{source:'offline',key:JSON.stringify(['offline',pack.id]),id:pack.id,
      status:pack.status,urgent,time:pack.updatedAt}];
  });
}

function reconcile(current: Map<string, string>, notices: Notice[]) {
  if (!current.size) return current;
  const active = new Map(notices.map(row => [row.key,row.status]));
  const retained = new Map([...current].filter(([key,status]) => active.get(key) === status));
  return retained.size === current.size ? current : retained;
}

export default function NotificationCenter(props: Props) {
  const {ownerId,uploads,downloads,onUnread,open,onClose} = props;
  const { t } = useTranslation();
  const sync = useSync();
  const capture = useActionScope(ownerId);
  const [history,setHistory] = useState<Notice[]>([]);
  const [packs,setPacks] = useState<Notice[]>([]);
  const [partial,setPartial] = useState(false);
  const [unavailable,setUnavailable] = useState<Source[]>([]);
  const [loading,setLoading] = useState(false);
  const [refresh,setRefresh] = useState(0);
  const [read,setRead] = useState(() => new Map<string,string>());
  const [hidden,setHidden] = useState(() => new Map<string,string>());
  const [resolved,setResolved] = useState(() => new Map<string,string>());
  const [source,setSource] = useState<Source | 'all'>('all');
  const [recent,setRecent] = useState(false);
  const [message,setMessage] = useState('');
  const [reviewing,setReviewing] = useState(false);
  const pending = useRef(false);
  const panel = useRef<HTMLDivElement>(null);
  const generation = useRef(0);
  const syncMatches = sync.ownerId === ownerId;
  const refreshConflicts = sync.conflicts.refetch;
  const refreshStatus = sync.status.refetch;
  useModalFocus(panel, onClose, open);

  // The existing observers own ongoing updates. Open and Retry each take a
  // single bounded snapshot. Failure of one source leaves the others usable.
  useEffect(() => {
    if (!open) return;
    const epoch = ++generation.current;
    const current = capture();
    const valid = () => current() && generation.current === epoch;
    setMessage('');
    setReviewing(false);
    setLoading(true);
    setUnavailable([]);
    const readSource = async (name: Source, action: () => Promise<void>) => {
      try { await action(); }
      catch {
        if (!valid()) return;
        if (name === 'transfer') { setHistory([]); setPartial(false); }
        if (name === 'offline') setPacks([]);
        setUnavailable(previous => [...previous,name]);
      }
    };
    void Promise.all([
      readSource('transfer', async () => {
        const data = await readTransferActivity(ownerId);
        if (!valid()) return;
        setPartial(data.totalJobs != null ? data.jobs.length < data.totalJobs : data.jobs.length >= 500);
        setHistory(data.jobs.slice(0,500).map(historicalNotice).filter((row): row is Notice => Boolean(row)));
      }),
      readSource('offline', async () => {
        const data = await readOfflinePacks(ownerId);
        if (valid()) setPacks(packNotices(data.packs));
      }),
      readSource('sync', async () => {
        if (!syncMatches) throw Error('ACCOUNT_CHANGED');
        const status = await refreshStatus({throwOnError:true,cancelRefetch:false});
        if (valid() && status.data?.conflicts) await refreshConflicts({throwOnError:true,cancelRefetch:false});
      }),
    ]).then(() => { if (valid()) setLoading(false); });
    return () => { generation.current++; pending.current=false; };
  },[open,ownerId,refresh,capture,syncMatches,refreshStatus,refreshConflicts]);

  const {rows,limited,historyOnly} = useMemo(() => {
    const all = new Map<string,Notice>();
    for (const row of history) all.set(row.key,row);
    for (const item of [...uploads,...downloads]) {
      if (item.ownerId !== ownerId) continue;
      const row = transferNotice(item,true);
      if (row) all.set(row.key,row);
      else all.delete(jobKey('filename' in item ? 'download' : 'upload',item.id));
    }
    // Once a live queue item replaces a snapshot, clearing it must not
    // resurrect the older status. Keep only rows still owned by Activity.
    const historyOnly = history.filter(row => all.get(row.key) === row);
    if (syncMatches && sync.status.data?.conflicts && !sync.conflicts.isError) {
      for (const conflict of sync.conflicts.data ?? []) {
        const key = syncKey(conflict.pairId,conflict.relativePath);
        all.set(key,{source:'sync',key,urgent:true,status:'conflict',time:0});
      }
    }
    for (const row of packs) all.set(row.key,row);
    const ordered = [...all.values()].sort((a,b) => b.time - a.time);
    const urgent = ordered.filter(row => row.urgent);
    const resolved = ordered.filter(row => !row.urgent);
    return {rows:[...urgent,...resolved.slice(0,historyLimit)],limited:resolved.length > historyLimit,historyOnly};
  },[history,uploads,downloads,packs,ownerId,syncMatches,sync.status.data?.conflicts,sync.conflicts.data,sync.conflicts.isError]);

  useEffect(() => {
    if (historyOnly.length !== history.length) {
      setHistory(current => current === history ? historyOnly : current);
    }
  },[history,historyOnly]);

  useEffect(() => {
    setRead(current => reconcile(current,rows));
    setHidden(current => reconcile(current,rows));
    setResolved(current => reconcile(current,rows));
  },[rows]);

  const remaining = rows.filter(row => resolved.get(row.key) !== row.status && (row.urgent || hidden.get(row.key) !== row.status));
  const unread = remaining.filter(row => read.get(row.key) !== row.status).length;
  useEffect(() => { onUnread(unread); },[unread,onUnread]);
  const visible = remaining.filter(row => (recent || row.urgent) && (source === 'all' || source === row.source));
  const names = {transfer:t('common.transfers'),sync:t('settings.sync.title'),offline:t('workspace.tabs.offline')};
  const mark = (items: Notice[]) => setRead(previous => {
    const next = new Map(previous);
    for (const row of items) next.set(row.key,row.status);
    return next;
  });

  const review = async (row: Notice) => {
    if (pending.current) return;
    const epoch = generation.current;
    const current = capture();
    const valid = () => current() && epoch === generation.current;
    pending.current=true;
    setReviewing(true);
    setMessage('');
    try {
      if (await getCurrentAccountId() !== ownerId || !valid()) return;
      let navigate: (() => void) | undefined;
      if (row.source === 'sync') {
        const result = await refreshConflicts({throwOnError:true});
        if (result.data?.some(item => syncKey(item.pairId,item.relativePath) === row.key)) {
          navigate = () => reviewSyncConflicts(ownerId);
        } else if (valid()) {
          void refreshStatus();
        }
      } else if (row.source === 'offline') {
        const fresh = packNotices((await readOfflinePacks(ownerId)).packs);
        if (!valid()) return;
        setPacks(fresh);
        if (fresh.some(item => item.key === row.key && item.urgent === row.urgent)) {
          navigate = () => props.onOpenOffline({ownerId,id:row.id!});
        }
      } else if (row.live) {
        const job = (await listDesktopTransfers()).find(job => job.ownerId === ownerId && job.direction === row.direction && job.id === row.id);
        const fresh = job && historicalNotice({...job,ownerId});
        if (fresh && fresh.urgent === row.urgent) navigate = () => focusTransfer({ownerId,id:row.id!,direction:row.direction!});
      } else {
        const data = await readTransferActivity(ownerId);
        const job = data.jobs.find(job => job.id === row.id && job.direction === row.direction);
        if (job && historicalNotice(job)?.urgent === row.urgent) navigate = props.onOpenActivity;
        if (valid()) setHistory(data.jobs.map(historicalNotice).filter((item): item is Notice => Boolean(item)));
      }
      if (!valid()) return;
      if (!navigate) {
        // A native event may be delayed. Retire exactly the reviewed state,
        // leaving any subsequent failure of the same job visible.
        setResolved(previous => new Map(previous).set(row.key,row.status));
        setMessage(t('v5Activity.resolved'));
        return;
      }
      onClose();
      // The dialog returns focus to its opener before the chosen surface takes it.
      requestAnimationFrame(() => { if (current()) navigate(); });
    } catch {
      if (valid()) setMessage(t('common.operation_failed'));
    } finally {
      if (valid()) {
        pending.current=false;
        setReviewing(false);
      }
    }
  };
  if (!open) return null;
  const shortcut = (action: () => void) => { onClose(); action(); };
  return createPortal(<div className="fixed inset-0 z-[190] flex items-start justify-end bg-app-overlay p-4 sm:p-6"
    onMouseDown={event => {if (event.target === event.currentTarget) onClose();}}>
    <div ref={panel} role="dialog" aria-modal="true" aria-labelledby="desktop-notification-title" tabIndex={-1}
      className="flex max-h-full w-full max-w-lg flex-col rounded-2xl border border-app-border bg-app-surface text-app-text shadow-2xl">
      <header className="space-y-3 border-b border-app-border p-4">
        <div className="flex items-center justify-between gap-2">
          <h2 id="desktop-notification-title" className="text-lg font-semibold">{t('v5Activity.notifications')}</h2>
          <IconButton label={t('common.close')} onClick={onClose}><X className="h-4 w-4"/></IconButton>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" aria-pressed={!recent} variant={!recent?'primary':'secondary'} onClick={()=>setRecent(false)}>{t('activity.attention')}</Button>
          <Button size="sm" aria-pressed={recent} variant={recent?'primary':'secondary'} onClick={()=>setRecent(true)}>{t('v5Activity.recent')}</Button>
          <select aria-label={t('v5Activity.source')} className="app-select quiet-control ms-auto h-9 max-w-full border border-app-border bg-app-surface px-2 text-sm"
            value={source} onChange={event=>setSource(event.target.value as Source | 'all')}>
            <option value="all">{t('v5Activity.allSources')}</option>
            {sources.map(value => <option key={value} value={value}>{names[value]}</option>)}
          </select>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span role="status" className="text-xs text-app-text-secondary">{message || (loading ? t('common.loading') : t('v5Activity.unread', {count:unread}))}</span>
          <Button size="sm" disabled={!visible.some(row=>read.get(row.key)!==row.status)} onClick={()=>mark(visible)}>{t('v5Activity.markVisible')}</Button>
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto divide-y divide-app-border-subtle">
        {unavailable.length > 0 && <div role="alert" className="space-y-2 p-4 text-sm text-app-warning">
          <p>{t('v5Activity.unavailable', {sources:unavailable.map(value=>names[value]).join(', ')})}</p>
          <Button size="sm" disabled={loading} onClick={()=>setRefresh(value=>value+1)}>{t('common.retry')}</Button>
        </div>}
        {!visible.length && !loading && <p className="p-6 text-center text-sm text-app-text-secondary">{recent
          ? t('v5Activity.empty') : t('v5Activity.noAttention')}</p>}
        {visible.map(row => {
          const Icon = row.source === 'transfer' ? ArrowUpDown : row.source === 'sync' ? FolderSync : HardDrive;
          const label = row.source === 'sync' ? t('sync.conflict.title') : row.source === 'offline'
            ? t('offlinePacks.'+(row.status === 'error'?'failed':row.status)) : row.status === 'persistence'
              ? t('activity.category_persistence') : row.status === 'skipped' ? t('downloadCollision.skipped') : t('activity.status_'+row.status);
          const isRead = read.get(row.key) === row.status;
          const date = new Date(row.time);
          return <article key={row.key} className="flex items-start gap-3 p-4">
            <Icon className={`mt-1 h-4 w-4 shrink-0 ${row.urgent?'text-app-warning':'text-app-accent'}`} aria-hidden="true"/>
            <div className="min-w-0 flex-1 space-y-1">
              <div className="flex flex-wrap items-center gap-2 text-xs text-app-text-secondary">
                {row.direction ? t(row.direction === 'upload'?'activity.uploads':'activity.downloads') : names[row.source]}
                {row.time > 0 && Number.isFinite(date.getTime()) && <time dateTime={date.toISOString()}>{date.toLocaleString()}</time>}
                {!isRead && <span className="font-semibold text-app-accent">{t('v5Activity.new')}</span>}
              </div>
              <p className="text-sm font-medium">{label}</p>
              {row.problem && (row.problem.reason || row.problem.errorCategory) && <p className="text-xs text-app-text-secondary">{transferError(row.problem,t)}</p>}
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" disabled={reviewing} onClick={()=>void review(row)}>{t('v5Activity.review')}</Button>
                {!isRead && <Button size="sm" onClick={()=>mark([row])}>{t('v5Activity.markRead')}</Button>}
                {!row.urgent && <Button size="sm" onClick={()=>setHidden(previous=>new Map(previous).set(row.key,row.status))}>{t('v5Activity.hide')}</Button>}
              </div>
            </div>
          </article>;
        })}
      </div>
      <footer className="flex flex-wrap items-center gap-2 border-t border-app-border p-4">
        {(partial || limited) && <p className="w-full text-xs text-app-text-secondary">{t('v5Activity.partial')}</p>}
        <Button size="sm" onClick={()=>shortcut(props.onOpenActivity)}>{t('workspace.tabs.activity')}</Button>
        <Button size="sm" onClick={()=>shortcut(()=>props.onOpenOffline())}>{names.offline}</Button>
        {syncMatches && Boolean(sync.status.data?.conflicts) && <Button size="sm" onClick={()=>shortcut(()=>reviewSyncConflicts(ownerId))}>{names.sync}</Button>}
      </footer>
    </div>
  </div>,document.body);
}
