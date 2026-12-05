import { lazy, useEffect, useState } from 'react';
import { useSync } from '../../../context/SyncContext';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';

const SyncConflictList = lazy(() => import('./SyncConflictList').then(module => ({ default: module.SyncConflictList })));

export function SyncDashboard() {
  const { status } = useSync();
  const [dismissed, setDismissed] = useState(false);
  const count = status.data?.conflicts ?? 0;
  useEffect(() => { if (count > 0) setDismissed(false); }, [count]);
  return count > 0 && !dismissed ? (
    <LazyFeatureBoundary nonModal>
      <SyncConflictList onClose={() => setDismissed(true)} />
    </LazyFeatureBoundary>
  ) : null;
}
