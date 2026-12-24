import { VIDEO_SERVICE_COMMAND } from "../../../ext/host/shared/video-service"

export function videoServerDefinition(expand: (template: readonly string[]) => string[]) {
  // Keep processing notifications and frame results on the existing direct MCP path.
  return { type: "local" as const, command: expand(VIDEO_SERVICE_COMMAND), environment: {}, enabled: true, codemode: false }
}
