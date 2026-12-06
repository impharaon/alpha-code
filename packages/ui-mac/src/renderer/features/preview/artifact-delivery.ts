// 云产物落盘与复核(spec「文件与产物能力保留映射」:云 RunArtifact 的认证流式下载、进度/取消/重试、落盘后校验和打开)。
//
// 下载只交描述符给 main(令牌与字节都不过 IPC),main 流式写进 `<项目>/.codepuppy/runs/<runId>/artifacts/`;
// 落盘后一律再走 `runArtifacts.verify` 全量 sha256 复核 —— 只有复核结论是 verified 才说「已校验」,
// 平台没给 sha256 的如实说「未校验」,不符直接失败。失败保留来源与原因,可重试;取消只取消下载本身。
import type { ArtifactInspectResult, CloudArtifactDownloadResult, CloudArtifactMeta, CloudArtifactProgress } from "../../../preload/types"

export type DeliveryPhase =
  | { status: "idle" }
  | { status: "downloading"; bytes: number; total?: number; percent?: number }
  | { status: "verifying" }
  | { status: "ready"; verification: "verified" | "unverified" }
  | { status: "failed"; stage: "download" | "verify"; message: string }
  | { status: "cancelled" }

export type DeliveryApi = {
  downloadArtifact(directory: string, runId: string, artifact: CloudArtifactMeta): Promise<CloudArtifactDownloadResult>
  cancelArtifactDownload(artifactId: string): Promise<{ ok: boolean }>
  onArtifactProgress(listener: (progress: CloudArtifactProgress) => void): () => void
  verify(directory: string, runId: string, artifactId: string): Promise<ArtifactInspectResult>
}

export type DeliveryTarget = { directory: string; runId: string; artifact: CloudArtifactMeta }

/** 复核结论 → 交付态。复核通过只认 `verified`;`unverified` 只在平台本就没给 sha256 时出现。 */
export function phaseOfVerify(result: ArtifactInspectResult): DeliveryPhase {
  if (!result.ok) return { status: "failed", stage: "verify", message: result.reason }
  const state = result.entry.local.state
  if (state === "verified") return { status: "ready", verification: "verified" }
  if (state === "unverified") return { status: "ready", verification: "unverified" }
  return { status: "failed", stage: "verify", message: state === "mismatch" ? "文件内容与记录的校验值不一致" : "文件不在磁盘上" }
}

/**
 * main 的下载失败码 → 用户读得懂的一句话。`detail` 只给日志(里面是期望与实收的 sha256、字节数等),
 * 不进界面;完整性不符归「校验未通过」(#1969)。
 */
function phaseOfDownloadFailure(error: string): Extract<DeliveryPhase, { status: "failed" }> {
  const failed = (stage: "download" | "verify", message: string) => ({ status: "failed" as const, stage, message })
  if (error === "sha256-mismatch" || error === "size-mismatch") return failed("verify", "下载到的文件和云端记录的不一致,可以重试")
  if (error === "network" || error === "retryable" || /^http-5\d\d$/.test(error)) return failed("download", "网络中断了,可以重试")
  if (error === "not-authenticated" || error === "unauthorized" || error === "forbidden") return failed("download", "登录已失效,重新登录后再试")
  if (error === "not-found") return failed("download", "云端已经没有这个文件")
  if (error === "over-limit") return failed("download", "文件超出允许下载的大小")
  if (error === "disk") return failed("download", "没能写进本机磁盘")
  return failed("download", "下载没有完成,可以重试")
}

export function deliveryBusy(phase: DeliveryPhase) {
  return phase.status === "downloading" || phase.status === "verifying"
}

export function createArtifactDelivery(api: DeliveryApi, target: DeliveryTarget) {
  let phase: DeliveryPhase = { status: "idle" }
  let attempt = 0
  const listeners = new Set<(phase: DeliveryPhase) => void>()
  const set = (next: DeliveryPhase) => {
    phase = next
    for (const listener of listeners) listener(next)
  }
  const stopProgress = api.onArtifactProgress((progress) => {
    if (progress.runId !== target.runId || progress.artifactId !== target.artifact.id || phase.status !== "downloading") return
    set({ status: "downloading", bytes: progress.bytes, total: progress.total, percent: progress.percent })
  })

  return {
    phase: () => phase,
    subscribe(listener: (phase: DeliveryPhase) => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    /** 下载并复核;在途时再调用不另起。也用作「重试」。 */
    async start() {
      if (deliveryBusy(phase)) return phase
      const mine = ++attempt
      set({ status: "downloading", bytes: 0, total: target.artifact.size })
      let downloaded: CloudArtifactDownloadResult
      try {
        downloaded = await api.downloadArtifact(target.directory, target.runId, target.artifact)
      } catch (error) {
        downloaded = { ok: false, error: error instanceof Error ? error.message : String(error) }
      }
      if (mine !== attempt) return phase
      if (!downloaded.ok) {
        set(downloaded.cancelled ? { status: "cancelled" } : phaseOfDownloadFailure(downloaded.error))
        return phase
      }
      set({ status: "verifying" })
      let verified: ArtifactInspectResult
      try {
        verified = await api.verify(target.directory, target.runId, target.artifact.id)
      } catch (error) {
        verified = { ok: false, reason: error instanceof Error ? error.message : String(error) }
      }
      if (mine === attempt) set(phaseOfVerify(verified))
      return phase
    },
    async cancel() {
      if (phase.status !== "downloading") return
      attempt++
      set({ status: "cancelled" })
      await api.cancelArtifactDownload(target.artifact.id)
    },
    dispose() {
      listeners.clear()
      stopProgress()
    },
  }
}

export type ArtifactDelivery = ReturnType<typeof createArtifactDelivery>

/** 生产接线:main 持有的下载与复核通道。 */
export function windowDeliveryApi(): DeliveryApi {
  return {
    downloadArtifact: (directory, runId, artifact) => window.api.cloud.downloadArtifact(directory, runId, artifact),
    cancelArtifactDownload: (artifactId) => window.api.cloud.cancelArtifactDownload(artifactId),
    onArtifactProgress: (listener) => window.api.cloud.onArtifactProgress(listener),
    verify: (directory, runId, artifactId) => window.api.runArtifacts.verify(directory, runId, artifactId),
  }
}
