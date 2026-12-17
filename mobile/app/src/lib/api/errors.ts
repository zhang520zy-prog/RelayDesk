import type { ApiErrorShape } from "./types";

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryable: boolean;
  readonly params?: Record<string, unknown>;
  /** true when the request never got a response (network failure) — outcome unknown for mutations */
  readonly uncertain: boolean;

  constructor(
    status: number,
    shape: ApiErrorShape,
    opts?: { uncertain?: boolean },
  ) {
    super(shape.message);
    this.name = "ApiError";
    this.status = status;
    this.code = shape.code;
    this.retryable = shape.retryable;
    this.params = shape.params;
    this.uncertain = opts?.uncertain ?? false;
  }

  static network(cause?: unknown): ApiError {
    return new ApiError(
      0,
      {
        code: "network_error",
        message: cause instanceof Error ? cause.message : "network failure",
        retryable: true,
      },
      { uncertain: true },
    );
  }

  get isAuth(): boolean {
    return this.status === 401;
  }
  get isClientTooOld(): boolean {
    return this.status === 426;
  }
  get isFeatureDisabled(): boolean {
    return this.status === 503 && this.code === "host_feature_disabled";
  }
  get isRateLimited(): boolean {
    return this.status === 429;
  }
}

export function asApiError(err: unknown): ApiError {
  if (err instanceof ApiError) return err;
  return ApiError.network(err);
}
