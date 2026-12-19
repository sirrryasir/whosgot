Throwaway self-signed certificate for the `wait --https` tests. Not a secret; it protects nothing.
Made with: openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 36500 -subj /CN=localhost
