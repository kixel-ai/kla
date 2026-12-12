export default {
	fetch(request) {
		const url = new URL(request.url);
		url.protocol = "https:";
		url.host = "klaw.kixel.me";
		if (url.pathname === "/kla.svg") url.pathname = "/klaw.svg";
		return Response.redirect(url, 301);
	},
};
