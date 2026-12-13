CLANG ?= clang
ownct.bpf.o: ownct.bpf.c
	$(CLANG) -O2 -g -Wall -Werror -target bpf -I/usr/include/$(shell $(CC) -dumpmachine) -c $< -o $@
install: ownct.bpf.o
	install -Dm644 $< $(DESTDIR)/usr/lib/loimi/$<
