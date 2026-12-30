# With GNU make: the shell starts the program, and its words go into a file.
made: hello
	./hello > $@ && test -s $@
hello: hello.o
	ld -o $@ $<
hello.o: hello.s
	as -o $@ $<
