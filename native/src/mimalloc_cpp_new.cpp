// Conforming C++17 global operator new / operator delete overrides for MSVC builds of r-interface.
// Routes vendored C++ (Luau compiler/AST) heap allocations through mimalloc instead of the Windows
// CRT heap, eliminating CRT heap fragmentation and page-fault churn under multi-threaded batch runs.

#include <cstddef>
#include <cstdint>
#include <new>

extern "C" {
void* mi_malloc(std::size_t size) noexcept;
void* mi_malloc_aligned(std::size_t size, std::size_t alignment) noexcept;
void mi_free(void* p) noexcept;
// mi_option_eager_commit == 3 in mimalloc v2/v3 (verified by const assert in native/src/main.rs).
void mi_option_set_enabled_default(int option, bool enable) noexcept;
}

namespace {

constexpr int MI_OPTION_EAGER_COMMIT = 3;

// Runs synchronously on the main thread during CRT C initialization (.CRT$XIB), before C++ static
// constructors (.CRT$XCU) and before Rust's main() or any worker threads start. Ensures mimalloc's
// very first segment commit respects eager_commit = false (unless MIMALLOC_EAGER_COMMIT is set in
// the environment) without racing with concurrent allocations or regressing peak commit.
int __cdecl r_interface_mimalloc_preinit() noexcept {
    mi_option_set_enabled_default(MI_OPTION_EAGER_COMMIT, false);
    return 0;
}

#pragma section(".CRT$XIB", read)
__declspec(allocate(".CRT$XIB")) static int (__cdecl* const r_interface_mimalloc_preinit_ptr)() noexcept = r_interface_mimalloc_preinit;

inline void* alloc_or_throw(std::size_t size) {
    if (size == 0) {
        size = 1;
    }
    for (;;) {
        if (void* ptr = mi_malloc(size)) {
            return ptr;
        }
        if (std::new_handler handler = std::get_new_handler()) {
            handler();
        } else {
            throw std::bad_alloc();
        }
    }
}

inline void* alloc_aligned_or_throw(std::size_t size, std::size_t align) {
    if (size == 0) {
        size = 1;
    }
    for (;;) {
        if (void* ptr = mi_malloc_aligned(size, align)) {
            return ptr;
        }
        if (std::new_handler handler = std::get_new_handler()) {
            handler();
        } else {
            throw std::bad_alloc();
        }
    }
}

inline void* alloc_nothrow(std::size_t size) noexcept {
    try {
        return alloc_or_throw(size);
    } catch (...) {
        return nullptr;
    }
}

inline void* alloc_aligned_nothrow(std::size_t size, std::size_t align) noexcept {
    try {
        return alloc_aligned_or_throw(size, align);
    } catch (...) {
        return nullptr;
    }
}

} // namespace

// Anchor symbol referenced by main.rs so the MSVC linker always pulls this object file ahead of
// the CRT's default operator new / delete definitions.
extern "C" void r_interface_mimalloc_cpp_new_init() noexcept {
    // Also reference the preinit pointer so LTCG/COMDAT folding cannot discard .CRT$XIB.
    volatile auto keep = r_interface_mimalloc_preinit_ptr;
    (void)keep;
    mi_option_set_enabled_default(MI_OPTION_EAGER_COMMIT, false);
}

// Scalar & array throwing operator new
void* operator new(std::size_t size) {
    return alloc_or_throw(size);
}

void* operator new[](std::size_t size) {
    return alloc_or_throw(size);
}

// Scalar & array nothrow operator new
void* operator new(std::size_t size, const std::nothrow_t&) noexcept {
    return alloc_nothrow(size);
}

void* operator new[](std::size_t size, const std::nothrow_t&) noexcept {
    return alloc_nothrow(size);
}

// C++17 over-aligned throwing & nothrow operator new
void* operator new(std::size_t size, std::align_val_t align) {
    return alloc_aligned_or_throw(size, static_cast<std::size_t>(align));
}

void* operator new[](std::size_t size, std::align_val_t align) {
    return alloc_aligned_or_throw(size, static_cast<std::size_t>(align));
}

void* operator new(std::size_t size, std::align_val_t align, const std::nothrow_t&) noexcept {
    return alloc_aligned_nothrow(size, static_cast<std::size_t>(align));
}

void* operator new[](std::size_t size, std::align_val_t align, const std::nothrow_t&) noexcept {
    return alloc_aligned_nothrow(size, static_cast<std::size_t>(align));
}

// Scalar & array operator delete (unsized, sized, nothrow)
void operator delete(void* ptr) noexcept {
    mi_free(ptr);
}

void operator delete[](void* ptr) noexcept {
    mi_free(ptr);
}

void operator delete(void* ptr, std::size_t) noexcept {
    mi_free(ptr);
}

void operator delete[](void* ptr, std::size_t) noexcept {
    mi_free(ptr);
}

void operator delete(void* ptr, const std::nothrow_t&) noexcept {
    mi_free(ptr);
}

void operator delete[](void* ptr, const std::nothrow_t&) noexcept {
    mi_free(ptr);
}

// C++17 over-aligned operator delete (unsized, sized, nothrow)
void operator delete(void* ptr, std::align_val_t) noexcept {
    mi_free(ptr);
}

void operator delete[](void* ptr, std::align_val_t) noexcept {
    mi_free(ptr);
}

void operator delete(void* ptr, std::size_t, std::align_val_t) noexcept {
    mi_free(ptr);
}

void operator delete[](void* ptr, std::size_t, std::align_val_t) noexcept {
    mi_free(ptr);
}

void operator delete(void* ptr, std::align_val_t, const std::nothrow_t&) noexcept {
    mi_free(ptr);
}

void operator delete[](void* ptr, std::align_val_t, const std::nothrow_t&) noexcept {
    mi_free(ptr);
}
