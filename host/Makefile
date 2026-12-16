CXX = clang++
OUT ?= ../target/magic-host

.PHONY: all
all:
	@test -n "$(WASMTIME_DIR)" || (echo "Set WASMTIME_DIR to the Wasmtime C API directory" >&2 && exit 1)
	mkdir -p "$(dir $(OUT))"
	$(CXX) -std=c++20 -pthread -Wall -Wextra -Werror -isystem "$(WASMTIME_DIR)/include" main.cc \
		-L"$(WASMTIME_DIR)/lib" -lwasmtime -Wl,-rpath,"$(abspath $(WASMTIME_DIR))/lib" -o "$(OUT)"
