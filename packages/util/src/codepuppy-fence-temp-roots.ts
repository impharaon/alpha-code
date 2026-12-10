/**
 * The process fence's unconditionally writable temporary roots (process-fence-profile W11 /private/tmp, W12
 * /private/var/folders, i.e. $TMPDIR), as the real paths Seatbelt matches. One copy: the fence renders these rows, and the
 * engine's external-directory rules leave them unasked (ruling S3, 0.3.6 window: `cd /tmp` raised folder cards for a place
 * every fenced command may already write).
 */
export const FENCE_TEMP_ROOTS = { W11: "/private/tmp", W12: "/private/var/folders" } as const
