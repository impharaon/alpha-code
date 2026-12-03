// #1895: consumer-facing names for the producer contracts. Every shape is an alias of `types.generated.ts`
// (generated from the vendored schemas; `check:vendor` fails when it drifts) — none is restated by hand.
// Aliases only narrow where a decoder post-condition narrows (e.g. `decodeTokenClaims` accepts only the
// `platform_access` branch).
import type * as Gen from "./types.generated"

export type {
  AccountStatusV1,
  AccountSummaryV1,
  ApiErrorV1,
  ArtifactDescriptorV1,
  ArtifactListV1,
  ByokCatalogV2,
  CatalogChannelMetadataV1,
  CatalogSnapshotV1,
  CatalogTrustV1,
  ChatArchiveKeywordsResponseV1,
  ChatArchiveTurnRequestV1,
  ChatArchiveTurnResponseV1,
  CloudJobAcceptedV1,
  CloudJobCancelResultV1,
  CloudJobRequestV1,
  CloudJobSseEventV1,
  CloudJobStatusV1,
  DecideResultV1,
  DecideRequestV1,
  ImageGenerationInputV1,
  ImageGenerationResultV1,
  VisionRequestV1,
  WebFetchRequestV1,
  WebSearchRequestV1,
  LedgerPageV1,
  ModelCatalogV4,
  UploadManifestV1,
  VideoJobResultV1,
  VideoModelsV1,
  VideoUnderstandingInputV1,
  VideoUnderstandingResultV1,
  VisionResultV1,
  WebFetchResultV1,
  WebSearchResultV1,
} from "./types.generated"

/** The desktop's own credential: `decodeTokenClaims` rejects every other `token_use` branch. */
export type TokenClaimsV1 = Extract<Gen.TokenClaimsV1, { token_use: "platform_access" }>
/** Purposes the desktop requests. `account.keys.manage` is issued only to the web console, never
 *  to the desktop — see codepuppy-auth.cases.ts. */
export type RoutePurpose = Exclude<TokenClaimsV1["purpose"], "account.keys.manage">
export type UploadConsentClaimsV1 = Extract<Gen.TokenClaimsV1, { token_use: "upload_consent" }>
export type EgressDeclarationV1 = Gen.UploadManifestV1["egress"][number]

// #640 / platform#101: a ledger entry is an append-only fact — signed `amount` whose unit is chosen by
// `domain` (wallet = fen, allowance = credits), `seq` is the page cursor, `created_at` is epoch ms.
export type LedgerEntryV1 = Gen.LedgerPageV1["transactions"][number]
export type LedgerFactKindV1 = LedgerEntryV1["kind"]

/** #1754: the vendor is an open string; the desktop only owns which vendors get a dedicated icon. */
export type ModelBrandV1 = string
export type ModelVariants = NonNullable<Gen.ModelCatalogV4["data"][number]["display"]["variants"]>

/** platform#255: `cancelling` = cancel accepted but not closed — never shown as `cancelled`. */
export type CloudJobPublicStatusV1 = Gen.CloudJobStatusV1["status"]

export type AccountStatusAdmissionV1 = Gen.AccountStatusV1["account"]["admission"]
export type AccountStatusWindowV1 = NonNullable<Gen.AccountStatusV1["account"]["plan"]["window5h"]>

export type VideoModelKey = NonNullable<Gen.VideoUnderstandingInputV1["model"]>
export type VideoSourceRange = Gen.VideoUnderstandingInputV1["source_range"]

export type ContractValues = {
  VideoUnderstandingInputV1: Gen.VideoUnderstandingInputV1
  VideoModelsV1: Gen.VideoModelsV1
  VideoUnderstandingResultV1: Gen.VideoUnderstandingResultV1
  VideoJobResultV1: Gen.VideoJobResultV1
  TokenClaimsV1: Gen.TokenClaimsV1
  UploadManifestV1: Gen.UploadManifestV1
  LedgerPageV1: Gen.LedgerPageV1
  ModelCatalogV4: Gen.ModelCatalogV4
  ByokCatalogV2: Gen.ByokCatalogV2
  CloudJobRequestV1: Gen.CloudJobRequestV1
  CloudJobAcceptedV1: Gen.CloudJobAcceptedV1
  CloudJobStatusV1: Gen.CloudJobStatusV1
  CloudJobSseEventV1: Gen.CloudJobSseEventV1
  CloudJobCancelResultV1: Gen.CloudJobCancelResultV1
  ArtifactListV1: Gen.ArtifactListV1
  ArtifactDescriptorV1: Gen.ArtifactDescriptorV1
  AccountStatusV1: Gen.AccountStatusV1
  ApiErrorV1: Gen.ApiErrorV1
  WebSearchResultV1: Gen.WebSearchResultV1
  WebFetchResultV1: Gen.WebFetchResultV1
  VisionResultV1: Gen.VisionResultV1
  DecideResultV1: Gen.DecideResultV1
  WebSearchRequestV1: Gen.WebSearchRequestV1
  WebFetchRequestV1: Gen.WebFetchRequestV1
  VisionRequestV1: Gen.VisionRequestV1
  DecideRequestV1: Gen.DecideRequestV1
  ImageGenerationInputV1: Gen.ImageGenerationInputV1
  ImageGenerationResultV1: Gen.ImageGenerationResultV1
  AccountSummaryV1: Gen.AccountSummaryV1
  ChatArchiveTurnRequestV1: Gen.ChatArchiveTurnRequestV1
  ChatArchiveTurnResponseV1: Gen.ChatArchiveTurnResponseV1
  ChatArchiveKeywordsResponseV1: Gen.ChatArchiveKeywordsResponseV1
  CatalogTrustV1: Gen.CatalogTrustV1
  CatalogChannelMetadataV1: Gen.CatalogChannelMetadataV1
  CatalogSnapshotV1: Gen.CatalogSnapshotV1
}
