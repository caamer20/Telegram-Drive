import { lazy, useEffect, useState } from 'react';
import { useSync } from '../../../context/SyncContext';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';

const SyncConflictList = lazy(() => import('./SyncConflictList').then(module => ({ default: module.SyncConflictList })));

const reviewEvent = 'telegram-drive-review-conflicts';
export function reviewSyncConflicts(ownerId: string) {
  window.dispatchEvent(new CustomEvent(reviewEvent, { detail: ownerId }));
}

export function SyncDashboard({ownerId}: {ownerId?: string | null}) {
  const sync = useSync();
  if (!sync.ownerId || (ownerId !== undefined && ownerId !== sync.ownerId)) return null;
  return <OwnedSyncDashboard key={sync.ownerId} ownerId={sync.ownerId} count={sync.status.data?.conflicts ?? 0} />;
}

function OwnedSyncDashboard({ownerId, count}: {ownerId: string; count: number}) {
  const [dismissed, setDismissed] = useState(false);
  const [review, setReview] = useState(false);
  useEffect(() => {
    if (count) setDismissed(false);
    else setReview(false);
  }, [count]);
  useEffect(() => {
    const show = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== ownerId) return;
      setReview(true);
      setDismissed(false);
    };
    window.addEventListener(reviewEvent, show);
    return () => window.removeEventListener(reviewEvent, show);
  }, [ownerId]);
  return (review || count > 0) && !dismissed ? (
    <LazyFeatureBoundary nonModal>
      <SyncConflictList review={review} onClose={() => {setDismissed(true); setReview(false);}} />
    </LazyFeatureBoundary>
  ) : null;
}
