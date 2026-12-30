/** `ToastItem` props held back until `release`, so a test can close the dialog on a mounted toast. */
export function heldBackProps(over: { dismissal: 'transient'; timeoutMs: number; onTimeout: (id: string) => void }) {
  const props = $state({
    id: 't1',
    content: 'Hello',
    level: 'info' as const,
    postedAt: Date.now(),
    onUserDismiss: () => {},
    heldBack: true,
    ...over,
  })
  return {
    props,
    release: () => {
      props.heldBack = false
    },
  }
}
