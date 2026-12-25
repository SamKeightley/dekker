/*
 * dekker_sandbox.h — OS Process Sandboxing Runtime Auto-Derived from
 * `[ModulePolicy(ForbidCapabilities = [...])]` (Phase 6 / Task P6.4, #62)
 *
 * SPDX-License-Identifier: MIT
 *
 * Provides deterministic, zero-`malloc`, cross-platform process confinement:
 *   - Linux: builds a strict seccomp-BPF filter program (`struct sock_filter`)
 *     from a `DkCapMask` capability bitmask (forbidding `Net`, `Fs`, and/or
 *     `Exec` syscalls with `EPERM` or `SECCOMP_RET_KILL_PROCESS`) plus
 *     `prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)`.
 *   - Windows: configures a restricted Job Object (`JOB_OBJECT_LIMIT_ACTIVE_PROCESS`)
 *     matching forbidden process-spawning capabilities.
 *   - Pure policy-to-filter construction (`dk_sandbox_build_bpf`) can be
 *     inspected and unit-tested deterministically without irreversibly locking
 *     the calling test process.
 */

#ifndef DEKKER_SANDBOX_H
#define DEKKER_SANDBOX_H

#if !defined(_WIN32)
#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE
#endif
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#endif

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#elif defined(__linux__)
#include <errno.h>
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * Capability Bitmask Mirroring Dekker `[ModulePolicy(ForbidCapabilities)]`
 * ------------------------------------------------------------------------- */

typedef enum DkCapBit {
    DK_CAP_NONE    = 0u,
    DK_CAP_NET     = 1u << 0, /* socket / connect / bind / listen / sendto */
    DK_CAP_FS      = 1u << 1, /* open / openat / creat / unlink / unlinkat / rename */
    DK_CAP_EXEC    = 1u << 2, /* execve / execveat / fork / vfork */
    DK_CAP_FFI     = 1u << 3, /* policy metadata flag */
    DK_CAP_MMIO    = 1u << 4, /* policy metadata flag */
    DK_CAP_ALL     = 0x1Fu
} DkCapBit;

typedef enum DkSandboxAction {
    DK_SANDBOX_ERRNO_EPERM = 0u, /* Return -EPERM deterministically on forbidden syscall */
    DK_SANDBOX_KILL_PROC   = 1u  /* Terminate process immediately on forbidden syscall */
} DkSandboxAction;

typedef struct DkSandboxPolicy {
    uint32_t        forbid_mask; /* Bitwise OR of DkCapBit values */
    DkSandboxAction action;
    bool            no_new_privs;
} DkSandboxPolicy;

/* Maximum number of blocked syscalls emitted into a static seccomp-BPF program */
#define DK_SANDBOX_MAX_SYSCALLS 64u
#define DK_SANDBOX_MAX_BPF_INSNS 128u

typedef struct DkSandboxPlan {
    uint32_t forbid_mask;
    uint32_t blocked_count;
    uint32_t blocked_syscalls[DK_SANDBOX_MAX_SYSCALLS];
    bool     supported_on_host;
    bool     truncated;
} DkSandboxPlan;

static inline DkSandboxPolicy dk_sandbox_policy_from_forbid(uint32_t forbid_mask) {
    DkSandboxPolicy pol;
    pol.forbid_mask = forbid_mask;
    pol.action = DK_SANDBOX_ERRNO_EPERM;
    pol.no_new_privs = true;
    return pol;
}

static inline void dk_sandbox_plan_push(DkSandboxPlan *plan, uint32_t nr) {
    for (uint32_t i = 0u; i < plan->blocked_count; i++) {
        if (plan->blocked_syscalls[i] == nr) return;
    }
    if (plan->blocked_count >= DK_SANDBOX_MAX_SYSCALLS) {
        plan->truncated = true;
        return;
    }
    plan->blocked_syscalls[plan->blocked_count++] = nr;
}

/* Populates a deterministic list of host syscalls denied by `pol`. */
static inline DkSandboxPlan dk_sandbox_plan(const DkSandboxPolicy *pol) {
    DkSandboxPlan plan;
    memset(&plan, 0, sizeof(plan));
    if (!pol) return plan;
    plan.forbid_mask = pol->forbid_mask;

#if defined(__linux__)
    plan.supported_on_host = true;
    if (pol->forbid_mask & DK_CAP_NET) {
#ifdef __NR_socket
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_socket);
#endif
#ifdef __NR_connect
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_connect);
#endif
#ifdef __NR_bind
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_bind);
#endif
#ifdef __NR_listen
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_listen);
#endif
#ifdef __NR_accept
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_accept);
#endif
#ifdef __NR_accept4
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_accept4);
#endif
#ifdef __NR_sendto
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_sendto);
#endif
#ifdef __NR_socketpair
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_socketpair);
#endif
#ifdef __NR_sendmsg
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_sendmsg);
#endif
#ifdef __NR_sendmmsg
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_sendmmsg);
#endif
#ifdef __NR_io_uring_setup
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_io_uring_setup);
#endif
    }
    if (pol->forbid_mask & DK_CAP_FS) {
#ifdef __NR_openat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_openat);
#endif
#ifdef __NR_openat2
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_openat2);
#endif
#ifdef __NR_open
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_open);
#endif
#ifdef __NR_creat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_creat);
#endif
#ifdef __NR_unlinkat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_unlinkat);
#endif
#ifdef __NR_unlink
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_unlink);
#endif
#ifdef __NR_rename
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_rename);
#endif
#ifdef __NR_renameat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_renameat);
#endif
#ifdef __NR_renameat2
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_renameat2);
#endif
#ifdef __NR_mkdir
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_mkdir);
#endif
#ifdef __NR_mkdirat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_mkdirat);
#endif
#ifdef __NR_linkat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_linkat);
#endif
#ifdef __NR_symlinkat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_symlinkat);
#endif
#ifdef __NR_chmod
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_chmod);
#endif
#ifdef __NR_fchmodat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_fchmodat);
#endif
#ifdef __NR_truncate
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_truncate);
#endif
#ifdef __NR_io_uring_setup
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_io_uring_setup);
#endif
    }
    if (pol->forbid_mask & DK_CAP_EXEC) {
#ifdef __NR_execve
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_execve);
#endif
#ifdef __NR_execveat
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_execveat);
#endif
#ifdef __NR_fork
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_fork);
#endif
#ifdef __NR_vfork
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_vfork);
#endif
#ifdef __NR_clone
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_clone);
#endif
#ifdef __NR_clone3
        dk_sandbox_plan_push(&plan, (uint32_t)__NR_clone3);
#endif
    }
#elif defined(_WIN32)
    /* Win32 Job Objects can confine process spawning (DK_CAP_EXEC), not Net/Fs. */
    plan.supported_on_host = ((pol->forbid_mask & (DK_CAP_NET | DK_CAP_FS)) == 0u);
#else
    plan.supported_on_host = false;
#endif
    return plan;
}

#if defined(__linux__)

static inline uint32_t dk_sandbox_host_audit_arch(void) {
#if defined(__x86_64__)
    return (uint32_t)AUDIT_ARCH_X86_64;
#elif defined(__aarch64__)
    return (uint32_t)AUDIT_ARCH_AARCH64;
#elif defined(__riscv) && (__riscv_xlen == 64)
    return (uint32_t)AUDIT_ARCH_RISCV64;
#else
    return 0u;
#endif
}

/* Compiles `pol` into a classic BPF filter (`out_insns`, max `out_cap` insns).
 * Returns instruction count (> 0) on success, or 0 if unsupported/buffer too small. */
static inline uint32_t dk_sandbox_build_bpf(
    const DkSandboxPolicy *pol,
    struct sock_filter *out_insns,
    uint32_t out_cap
) {
    if (!pol || !out_insns) return 0u;
    uint32_t arch = dk_sandbox_host_audit_arch();
    if (arch == 0u) return 0u;

    DkSandboxPlan plan = dk_sandbox_plan(pol);
    if (plan.truncated || plan.blocked_count > 250u) return 0u;
    uint32_t needed = 6u + plan.blocked_count;
    if (needed > out_cap) return 0u;

    uint32_t deny_ret = (pol->action == DK_SANDBOX_KILL_PROC)
                            ? (uint32_t)SECCOMP_RET_KILL_PROCESS
                            : (uint32_t)(SECCOMP_RET_ERRNO | ((uint32_t)EPERM & SECCOMP_RET_DATA));

    uint32_t pc = 0u;
    out_insns[pc++] = (struct sock_filter)BPF_STMT(BPF_LD | BPF_W | BPF_ABS, (uint32_t)offsetof(struct seccomp_data, arch));
    out_insns[pc++] = (struct sock_filter)BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, arch, 1u, 0u);
    out_insns[pc++] = (struct sock_filter)BPF_STMT(BPF_RET | BPF_K, (uint32_t)SECCOMP_RET_KILL_PROCESS);
    out_insns[pc++] = (struct sock_filter)BPF_STMT(BPF_LD | BPF_W | BPF_ABS, (uint32_t)offsetof(struct seccomp_data, nr));

    uint32_t deny_idx = 4u + plan.blocked_count + 1u;
    for (uint32_t i = 0u; i < plan.blocked_count; i++) {
        uint8_t jt = (uint8_t)(deny_idx - (pc + 1u));
        out_insns[pc++] = (struct sock_filter)BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, plan.blocked_syscalls[i], jt, 0u);
    }
    out_insns[pc++] = (struct sock_filter)BPF_STMT(BPF_RET | BPF_K, (uint32_t)SECCOMP_RET_ALLOW);
    out_insns[pc++] = (struct sock_filter)BPF_STMT(BPF_RET | BPF_K, deny_ret);
    return pc;
}

/* Applies `PR_SET_NO_NEW_PRIVS` and installs the seccomp-BPF filter on the
 * current thread/process. Irreversible once installed! */
static inline bool dk_sandbox_apply(const DkSandboxPolicy *pol) {
    if (!pol) return false;
    struct sock_filter insns[DK_SANDBOX_MAX_BPF_INSNS];
    uint32_t len = dk_sandbox_build_bpf(pol, insns, DK_SANDBOX_MAX_BPF_INSNS);
    if (len == 0u) return false;

    if (pol->no_new_privs) {
        if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) {
            return false;
        }
    }
    struct sock_fprog prog;
    prog.len = (unsigned short)len;
    prog.filter = insns;
    return prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog) == 0;
}

#elif defined(_WIN32)

static inline bool dk_sandbox_apply(const DkSandboxPolicy *pol) {
    if (!pol) return false;
    /* Win32 Job Objects cannot enforce network or filesystem confinement: fail closed. */
    if ((pol->forbid_mask & (DK_CAP_NET | DK_CAP_FS)) != 0u) {
        return false;
    }
    HANDLE job = CreateJobObjectA(NULL, NULL);
    if (!job) return false;
    if (pol->forbid_mask & DK_CAP_EXEC) {
        JOBOBJECT_BASIC_LIMIT_INFORMATION limits;
        memset(&limits, 0, sizeof(limits));
        limits.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.ActiveProcessLimit = 1u;
        if (!SetInformationJobObject(job, JobObjectBasicLimitInformation, &limits, sizeof(limits))) {
            CloseHandle(job);
            return false;
        }
    }
    bool ok = AssignProcessToJobObject(job, GetCurrentProcess()) != 0;
    if (!ok) {
        CloseHandle(job);
    }
    return ok;
}

#else

static inline bool dk_sandbox_apply(const DkSandboxPolicy *pol) {
    (void)pol;
    return false;
}

#endif

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_SANDBOX_H */
