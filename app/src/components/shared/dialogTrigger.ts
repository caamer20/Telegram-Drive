import type { MouseEvent } from 'react';

// WebKit doesn't always focus clicked buttons. Establish the actual trigger
// before the dialog's focus stack captures it. Keyboard shortcuts bypass this.
export function openFromButton(open: () => void) {
    return (event: MouseEvent<HTMLButtonElement>) => {
        event.currentTarget.focus({ preventScroll: true });
        open();
    };
}
