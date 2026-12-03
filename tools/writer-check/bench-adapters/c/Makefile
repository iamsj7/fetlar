# libxlsxwriter from Homebrew (brew install libxlsxwriter)
PREFIX ?= $(shell brew --prefix libxlsxwriter)
bench: bench.c
	cc -O2 -I$(PREFIX)/include -L$(PREFIX)/lib -o bench bench.c -lxlsxwriter -lz
